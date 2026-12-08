//! Model and command discovery may take a subprocess round trip; keep the manager responsive.
use super::{Command, Manager, PathBuf, Result, Store, Value, driver, json};

impl Manager {
    pub(super) fn discover(&self, key: i64, id: Value, query: Command) -> Result<()> {
        self.store.replied(key, json!({"pending":true}))?;
        let path = self.path.clone();
        tokio::spawn(async move {
            let result = match query {
                Command::Options { harness } => driver::catalog(&harness).await,
                Command::Invocations {
                    harness,
                    cwd,
                    session,
                    skills,
                } => {
                    let target = match session {
                        Some(id) => Store::open(&path)
                            .and_then(|store| store.session(&id))
                            .map(|(h, dir, _)| (h, PathBuf::from(dir))),
                        None => Ok((harness, cwd)),
                    };
                    match target {
                        Ok((h, dir)) => driver::invocations(&h, &dir, skills).await,
                        Err(error) => Err(error),
                    }
                }
                _ => unreachable!(),
            };
            if let Ok(store) = Store::open(&path) {
                let response = match result {
                    Ok(result) => json!({"id":id,"result":result}),
                    Err(e) => json!({"id":id,"error":e.to_string()}),
                };
                let _ = store.replied(key, response);
            }
        });
        Ok(())
    }
}
