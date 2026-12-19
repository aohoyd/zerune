use super::{Manager, Policy, Reply, Worktree};
use crate::store::turn_review::{Event, project_id};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;

pub(in crate::service) struct Configuration {
    call: i64,
    id: Value,
    session: String,
    generation: i64,
    action: Event,
    expected: String,
    project: Result<Option<String>>,
}

impl Manager {
    pub(in crate::service) fn set_turn_capture(&mut self, enabled: bool) -> Result<Value> {
        self.store.set_turn_capture(enabled)?;
        if !enabled {
            for live in self.live.values_mut() {
                live.review = None;
            }
            self.invalidate_reviews(None);
        }
        Ok(json!({"enabled":enabled}))
    }

    pub(in crate::service) fn configure_turn_review(
        &mut self,
        call: i64,
        id: Value,
        session: String,
        expected: String,
        generation: i64,
        action: Event,
    ) -> Result<()> {
        let cwd = self
            .store
            .require_owned(&session)
            .and_then(|()| self.store.session(&session));
        self.store.replied(call, json!({"pending":true}))?;
        self.reviews.jobs.spawn(async move {
            let project = async {
                let cwd = PathBuf::from(cwd?.1);
                match Worktree::discover(cwd).await {
                    Ok(Some(tree)) => Ok(Some(tree.project)),
                    _ if matches!(action, Event::Clear) => Ok(None),
                    Err(error) => Err(error),
                    Ok(None) => anyhow::bail!("missing Git worktree"),
                }
            }
            .await;
            Reply::Configure(Box::new(Configuration {
                call,
                id,
                session,
                generation,
                action,
                expected,
                project,
            }))
        });
        Ok(())
    }

    pub(super) fn configured(&mut self, request: Configuration) -> Result<()> {
        let Configuration {
            call,
            id,
            session,
            generation,
            action,
            expected,
            project,
        } = request;
        let result = (|| -> Result<Value> {
            self.store.require_owned(&session)?;
            let project = match project? {
                Some(project) => project,
                None => self
                    .store
                    .saved_review_project(&session)?
                    .context("missing saved project")?,
            };
            ensure!(project_id(&project) == expected, "Git project changed");
            ensure!(
                generation == self.store.review_preference(&project)?.generation,
                "capture setting changed"
            );
            let invalidate = matches!(action, Event::Disable | Event::Clear);
            let preference = self.store.configure_review(&project, action)?;
            if invalidate {
                self.invalidate_reviews(Some(&project));
            }
            Ok(
                json!({"enabled":preference.state==Policy::Enabled,"generation":preference.generation}),
            )
        })();
        let reply = match result {
            Ok(value) => json!({"id":id,"result":value}),
            Err(error) => json!({"id":id,"error":error.to_string()}),
        };
        self.store.replied(call, reply)
    }
}
