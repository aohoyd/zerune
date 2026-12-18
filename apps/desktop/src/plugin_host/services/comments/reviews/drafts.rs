//! Private request drafts do not enter session comments or the composer.
use super::{Completer, JsError, JsResult};

pub(in super::super) fn path_hash(provider: bool, path: &str) -> JsResult<String> {
    use sha1::{Digest, Sha1};
    if !provider {
        return Err(JsError::runtime("Only the request provider can encode GitLab lines"));
    }
    Ok(format!("{:x}", Sha1::digest(path.as_bytes())))
}

pub(in super::super) fn access(
    provider: bool,
    url: String,
    account: String,
    expected: Option<String>,
    value: Option<String>,
    done: Completer,
) -> JsResult<()> {
    if !provider {
        return Err(JsError::runtime(
            "Only the request provider can access drafts",
        ));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use super::{server, with_app};
        use opencode_storage::StateClaim;
        use sha2::{Digest, Sha256};

        if !url.starts_with("https://")
            || url.len() > 4096
            || !matches!(account.parse::<u64>(), Ok(1..))
            || expected.is_some() != value.is_some()
            || value
                .as_ref()
                .is_some_and(|s| !s.starts_with('{') || s.len() > 1024 * 1024)
        {
            return Err(JsError::runtime("Invalid or oversized request drafts"));
        }
        let key = with_app("Comments.ReviewDraftsAsync", |app| {
            if !app.persists() || matches!(*app.source, crate::Source::Fixture) {
                return Err(JsError::runtime("Draft storage is unavailable"));
            }
            let owner = serde_json::json!([server(app), account, url]);
            Ok(format!("drafts:{:x}", Sha256::digest(owner.to_string())))
        })?;
        crate::storage::with_storage(move |storage| {
            storage.plugins().private_value(
                "change-request",
                &key,
                expected.zip(value),
                Box::new(move |result| match result {
                    StateClaim::Claimed => done.complete("saved".to_owned()),
                    StateClaim::Rejected(row) => {
                        done.complete(row.as_deref().unwrap_or("").to_owned())
                    }
                    StateClaim::Unavailable => done.reject("Draft storage is unavailable"),
                }),
            );
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (url, account, expected, value);
        done.reject("Private request drafts require desktop storage");
    }
    Ok(())
}
