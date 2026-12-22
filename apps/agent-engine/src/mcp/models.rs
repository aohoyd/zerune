use crate::driver;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(super) async fn list(args: &Value) -> Result<Value> {
    // Desktop calls bypass the stdio schema validator.
    let fields = args
        .as_object()
        .context("expected model listing arguments")?;
    ensure!(
        fields.keys().all(|key| key == "harness"),
        "expected only harness"
    );
    let harnesses = if fields.contains_key("harness") {
        vec![discover(super::field(args, "harness")?).await?]
    } else {
        futures::future::try_join_all(["codex", "claude-code", "opencode"].map(discover)).await?
    };
    Ok(json!({ "harnesses": harnesses }))
}

async fn discover(id: &str) -> Result<Value> {
    let driver = driver::driver(id)?;
    let installed = driver.installed();
    let mut row = json!({
        "harness": id,
        "name": driver.display_name(),
        "installed": installed,
        "models": [],
    });
    if !installed {
        return Ok(row);
    }

    // Keep account context hashes, cache policy and raw CLI diagnostics local.
    let mut catalog = driver::catalog_for(id, driver.as_ref()).await?;
    let fallback = catalog["source"] == "static";
    if let Some(models) = catalog["models"].as_array_mut()
        && !(fallback && models.is_empty())
    {
        for model in models {
            if let Some(fields) = model.as_object_mut() {
                fields.retain(|key, _| matches!(key.as_str(), "id" | "label" | "default"));
            }
        }
        row["models"] = catalog["models"].take();
        row["source"] = catalog["source"].take();
    } else {
        row["error"] = json!("Model discovery failed. Check CLI setup and sign-in.");
    }
    Ok(row)
}
