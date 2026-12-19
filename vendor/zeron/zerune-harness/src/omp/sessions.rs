use crate::{
    HarnessError,
    pi::sessions::{find_session, json_file, write_record},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) struct Store {
    root: PathBuf,
    agent: PathBuf,
}
pub(super) const PROFILE_VARS: &[&str] = &["OMP_PROFILE", "PI_PROFILE"];
pub(super) fn agent_dir(explicit: Option<PathBuf>) -> PathBuf {
    agent_dir_in(
        explicit,
        &crate::executable::home_or_current_dir(),
        &|key| std::env::var_os(key),
    )
}
pub(crate) fn agent_dir_in(
    explicit: Option<PathBuf>,
    home: &Path,
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> PathBuf {
    if let Some(dir) = explicit {
        return dir;
    }
    let set = |key| env(key).filter(|v| !v.is_empty());
    let root = home.join(set("PI_CONFIG_DIR").unwrap_or_else(|| ".omp".into()));
    let profile_dir = |name: String| root.join("profiles").join(name).join("agent");
    let named = |value: Option<std::ffi::OsString>| {
        let name = value?.to_string_lossy().trim().to_owned();
        let valid = name != "default"
            && !name.ends_with('.')
            && name.len() <= 64
            && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            });
        valid.then_some(name)
    };
    let profile = match env("OMP_PROFILE") {
        Some(value) => named(Some(value)),
        None => named(env("PI_PROFILE")),
    };
    if let Some(name) = profile {
        return profile_dir(name);
    }
    if let Some(dir) = set("PI_CODING_AGENT_DIR").map(PathBuf::from)
        && named(env("PI_PROFILE")).map(profile_dir).as_ref() != Some(&dir)
    {
        return dir;
    }
    root.join("agent")
}
impl Store {
    pub fn new(root: Option<PathBuf>, agent: Option<PathBuf>) -> Self {
        let agent = agent_dir(agent);
        Self {
            root: root.unwrap_or_else(|| agent.join("zeron-sessions")),
            agent,
        }
    }
    fn key(&self, id: &str) -> PathBuf {
        self.root
            .join(format!("{:x}.json", Sha256::digest(id.as_bytes())))
    }
    pub fn remember(&self, id: &str, file: &Path) -> Result<(), HarnessError> {
        if !file.is_absolute() {
            return Err(HarnessError::Protocol(
                "Oh My Pi returned a non-absolute session file".into(),
            ));
        }
        let mut record = json!({"sessionId":id,"sessionFile":file});
        let previous = json_file(&self.key(id));
        if previous["sessionFile"] == record["sessionFile"] && previous["submitted"] == true {
            record["submitted"] = json!(true);
        }
        write_record(&self.root, &self.key(id), &record)
    }
    pub fn mark_submitted(&self, id: &str) -> Result<(), HarnessError> {
        let mut record = json_file(&self.key(id));
        if record.is_object() && record["submitted"] != true {
            record["submitted"] = json!(true);
            write_record(&self.root, &self.key(id), &record)?;
        }
        Ok(())
    }
    pub fn never_submitted(&self, id: &str) -> bool {
        let record = json_file(&self.key(id));
        record.is_object() && record["submitted"] != true
    }
    pub fn resume_args(&self, id: &str, _cwd: &Path) -> Result<Vec<String>, HarnessError> {
        let file = self.resolve(id)?;
        Ok(vec!["--resume".into(), file.display().to_string()])
    }
    pub fn resolve(&self, id: &str) -> Result<PathBuf, HarnessError> {
        let candidates = json_file(&self.key(id))["sessionFile"]
            .as_str()
            .map(PathBuf::from)
            .into_iter()
            .collect();
        find_session(candidates, vec![self.agent.join("sessions")], id)
    }
}
