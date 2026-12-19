use crate::{CatalogFailure, CatalogFailureCode, HarnessError, ModelCatalog};
use std::{
    future::Future,
    time::{Duration, Instant},
};
use zerune_proto::Model;

#[derive(Default)]
pub(crate) struct Catalog {
    pub(crate) state: tokio::sync::Mutex<State>,
}

#[derive(Default)]
pub(crate) struct State {
    context: Option<[u8; 32]>,
    models: Option<Vec<Model>>,
    pub(crate) retry_at: Option<Instant>,
    error: Option<CatalogFailure>,
    completed_at: Option<Instant>,
}

impl Catalog {


    pub(crate) fn cached_for(&self, key: [u8; 32]) -> Option<Vec<Model>> {
        let state = self.state.try_lock().ok()?;
        if state.context != Some(key) {
            return None;
        }
        state.models.clone()
    }

    pub(crate) async fn get_with<F, Fut, K>(
        &self,
        force: bool,
        context: K,
        discover: F,
    ) -> Result<ModelCatalog, HarnessError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<Vec<Model>, HarnessError>>,
        K: Fn() -> Result<[u8; 32], HarnessError>,
    {
        self.get_with_timeout(force, Duration::from_secs(20), context, discover)
            .await
    }

    pub(crate) async fn get_with_timeout<F, Fut, K>(
        &self,
        force: bool,
        timeout: Duration,
        context: K,
        discover: F,
    ) -> Result<ModelCatalog, HarnessError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<Vec<Model>, HarnessError>>,
        K: Fn() -> Result<[u8; 32], HarnessError>,
    {
        let key = context()?;
        self.get_with_timeout_async(
            force,
            timeout,
            key,
            || std::future::ready(context()),
            discover,
        )
        .await
    }

    pub(crate) async fn get_with_timeout_async<F, Fut, K, KFut>(
        &self,
        force: bool,
        timeout: Duration,
        key: [u8; 32],
        recheck: K,
        mut discover: F,
    ) -> Result<ModelCatalog, HarnessError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<Vec<Model>, HarnessError>>,
        K: Fn() -> KFut,
        KFut: Future<Output = Result<[u8; 32], HarnessError>>,
    {
        let requested_at = Instant::now();
        let waited = self.state.try_lock().is_err();
        let mut state = self.state.lock().await;
        let prechecked = waited || state.context.is_some();
        if prechecked && !matches!(recheck().await, Ok(next) if next == key) {
            return Err(HarnessError::Protocol(
                "Harness credentials changed during model discovery; retry".into(),
            ));
        }
        if state.context == Some(key)
            && (state.completed_at.is_some_and(|at| at >= requested_at)
                || (!force && state.retry_at.is_some_and(|at| Instant::now() < at)))
        {
            return cached(&state).map(|models| ModelCatalog {
                models,
                source: "cache",
            });
        }
        if state.context != Some(key) {
            *state = State {
                context: Some(key),
                ..State::default()
            };
        }
        let refresh = async {
            let mut error = CatalogFailure {
                code: CatalogFailureCode::Failed,
                message: "model catalog unavailable".into(),
            };
            for attempt in 0..3 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(250 * attempt)).await;
                }
                match discover().await {
                    Ok(models) if !models.is_empty() => return Ok(models),
                    Ok(_) => {
                        error = CatalogFailure {
                            code: CatalogFailureCode::Failed,
                            message: "Harness returned an empty model catalog".into(),
                        }
                    }
                    Err(e) => error = e.into(),
                }
                if !error.code.allows_stale() || needs_cooldown(&error.message) {
                    break;
                }
            }
            Err(error)
        };
        let result = tokio::time::timeout(timeout, refresh)
            .await
            .unwrap_or_else(|_| {
                Err(CatalogFailure {
                    code: CatalogFailureCode::Timeout,
                    message: "Harness model discovery timed out".into(),
                })
            });
        if !matches!(recheck().await, Ok(next) if next == key) {
            *state = State::default();
            return Err(HarnessError::Protocol(
                "Harness credentials changed during model discovery; retry".into(),
            ));
        }
        let source = if result.is_ok() { "live" } else { "cache" };
        state.completed_at = Some(Instant::now());
        match result {
            Ok(models) => {
                state.models = Some(models);
                state.error = None;
                state.retry_at = Some(Instant::now() + Duration::from_secs(60));
            }
            Err(error) => {
                if !error.code.allows_stale() {
                    state.models = None;
                }
                tracing::warn!(code = %error.code, %error, retaining_catalog = state.models.is_some(), "Harness model refresh failed");
                let cooldown = if !error.code.allows_stale() || needs_cooldown(&error.message) {
                    60
                } else {
                    10
                };
                state.error = Some(error);
                state.retry_at = Some(Instant::now() + Duration::from_secs(cooldown));
            }
        }
        cached(&state).map(|models| ModelCatalog { models, source })
    }
}

fn needs_cooldown(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "rate limit",
        "rate-limit",
        "429",
        "unauthenticated",
        "unauthorized",
        "not authenticated",
        "isn't signed in",
        "auth_required",
        "401",
        "api key",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
}

fn cached(state: &State) -> Result<Vec<Model>, HarnessError> {
    state.models.clone().ok_or_else(|| {
        state
            .error
            .clone()
            .unwrap_or_else(|| CatalogFailure {
                code: CatalogFailureCode::Failed,
                message: "Harness model catalog is unavailable; retry".into(),
            })
            .into()
    })
}
