//! Node.js binding. Every operation runs on a worker thread and returns a
//! promise; `index.d.ts` describes the values.

use agent_changeset as core;
use agent_changeset::json::{self, value};
use napi::bindgen_prelude::{spawn_blocking, Buffer, Either};
use napi::{Error, Result, Status};
use napi_derive::napi;
use serde_json::{json, Value};

fn fail(error: core::Error) -> Error {
    // `index.js` turns this into an Error with a `code`.
    let paths = json::error_paths(&error);
    let text = json!({ "code": error.code(), "message": error.to_string(), "paths": paths });
    Error::new(Status::GenericFailure, text.to_string())
}

async fn run<T: Send + 'static>(work: impl FnOnce() -> core::Result<T> + Send + 'static) -> Result<T> {
    spawn_blocking(work)
        .await
        .map_err(|e| Error::new(Status::GenericFailure, format!("the operation stopped: {e}")))?
        .map_err(fail)
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|e| fail(core::Error::InvalidOptions(e.to_string())))
}

fn parse_actor(actor: Option<Value>) -> Result<Option<core::Actor>> {
    actor.map(parse).transpose()
}

#[napi]
pub struct Store {
    inner: core::Store,
}

#[napi(object)]
pub struct Edit {
    pub path: String,
    /// The SHA-256 the file must have; `null` if it must not exist.
    pub expected_sha256: Option<String>,
    /// The new contents; `null` deletes the file.
    pub content: Option<Either<String, Buffer>>,
    pub executable: Option<bool>,
}

#[napi]
impl Store {
    #[napi]
    pub async fn open(options: Value) -> Result<Store> {
        let options: core::StoreOptions = parse(options)?;
        Ok(Store { inner: run(move || core::Store::open(options)).await? })
    }

    #[napi(getter)]
    pub fn project_root(&self) -> String {
        self.inner.project_root().to_string_lossy().into_owned()
    }

    #[napi]
    pub fn recovered(&self) -> Value {
        value(self.inner.recovered())
    }

    #[napi]
    pub async fn begin(&self, id: String, actor: Option<Value>) -> Result<Changeset> {
        let store = self.inner.clone();
        let actor = parse_actor(actor)?;
        Ok(Changeset {
            inner: run(move || match actor {
                Some(actor) => store.begin_as(&id, actor),
                None => store.begin(&id),
            })
            .await?,
        })
    }

    #[napi]
    pub async fn history(&self, query: Option<Value>) -> Result<Value> {
        let store = self.inner.clone();
        let query: core::HistoryQuery = query.map(parse).transpose()?.unwrap_or_default();
        run(move || store.history(&query)).await.map(value)
    }

    #[napi]
    pub async fn history_diff(&self, record: String, path: String) -> Result<String> {
        let store = self.inner.clone();
        run(move || store.history_diff(&record, &path)).await
    }

    #[napi]
    pub async fn get(&self, id: String) -> Result<Changeset> {
        let store = self.inner.clone();
        Ok(Changeset { inner: run(move || store.get(&id)).await? })
    }

    #[napi]
    pub async fn list(&self) -> Result<Value> {
        let store = self.inner.clone();
        run(move || store.list()).await.map(value)
    }

    #[napi]
    pub async fn apply(&self, edits: Vec<Edit>, actor: Option<Value>) -> Result<Value> {
        let actor = parse_actor(actor)?;
        let store = self.inner.clone();
        let edits: Vec<core::Edit> = edits
            .into_iter()
            .map(|edit| core::Edit {
                path: edit.path,
                expected: edit.expected_sha256.map_or(core::Expected::Absent, core::Expected::Sha256),
                content: match edit.content {
                    None => core::Content::Delete,
                    Some(content) => core::Content::Write {
                        bytes: match content {
                            Either::A(text) => text.into_bytes(),
                            Either::B(bytes) => bytes.to_vec(),
                        },
                        executable: edit.executable,
                    },
                },
            })
            .collect();
        run(move || match actor {
            Some(actor) => store.apply_as(&edits, &actor),
            None => store.apply(&edits),
        })
        .await
        .map(|landing| json::landing(&landing))
    }

    #[napi]
    pub async fn usage(&self) -> Result<Value> {
        let store = self.inner.clone();
        run(move || store.usage())
            .await
            .map(|usage| json!({ "storeBytes": usage.store_bytes, "workspaceBytes": usage.workspace_bytes }))
    }

    #[napi]
    pub async fn collect_garbage(&self) -> Result<()> {
        let store = self.inner.clone();
        run(move || store.collect_garbage()).await
    }

    #[napi]
    pub async fn destroy(&self, force: Option<bool>) -> Result<()> {
        let store = self.inner.clone();
        run(move || store.destroy(force.unwrap_or(false))).await
    }
}

#[napi]
pub struct Changeset {
    inner: core::Changeset,
}

#[napi(object)]
pub struct LandOptions {
    pub approved: Option<Vec<String>>,
    pub allow_unrelated_changes: Option<bool>,
}

#[napi]
impl Changeset {
    #[napi(getter)]
    pub fn id(&self) -> String {
        self.inner.id().to_string()
    }

    #[napi(getter)]
    pub fn root(&self) -> String {
        self.inner.root().to_string_lossy().into_owned()
    }

    #[napi]
    pub async fn info(&self) -> Result<Value> {
        let changeset = self.inner.clone();
        run(move || changeset.info()).await.map(value)
    }

    #[napi]
    pub async fn capture(&self) -> Result<Value> {
        let changeset = self.inner.clone();
        run(move || changeset.capture()).await.map(value)
    }

    #[napi]
    pub async fn merge(&self) -> Result<Value> {
        let changeset = self.inner.clone();
        run(move || changeset.merge()).await.map(|merge| json::merge(&merge))
    }

    #[napi]
    pub async fn link(&self, folders: Vec<String>) -> Result<()> {
        let changeset = self.inner.clone();
        run(move || changeset.link(&folders)).await
    }

    #[napi]
    pub async fn make_private(&self, folders: Vec<String>) -> Result<()> {
        let changeset = self.inner.clone();
        run(move || changeset.make_private(&folders)).await
    }

    #[napi]
    pub async fn merged(&self) -> Result<Value> {
        let changeset = self.inner.clone();
        Ok(run(move || changeset.merged()).await?.map_or(Value::Null, |merged| json::merged(&merged)))
    }

    #[napi]
    pub async fn resolve(&self, paths: Vec<String>) -> Result<Value> {
        let changeset = self.inner.clone();
        run(move || changeset.resolve(&paths)).await.map(value)
    }

    /// `token` comes from a clean merge.
    #[napi]
    pub async fn land(&self, token: String, options: Option<LandOptions>) -> Result<Value> {
        let changeset = self.inner.clone();
        let options = options.map_or_else(core::LandOptions::default, |options| core::LandOptions {
            approved: options.approved.unwrap_or_default(),
            allow_unrelated_changes: options.allow_unrelated_changes.unwrap_or(false),
        });
        run(move || {
            let merged = changeset.merged()?.filter(|merged| merged.token() == token);
            changeset.land(&merged.ok_or(core::Error::StaleMerge)?, options)
        })
        .await
        .map(|landing| json::landing(&landing))
    }

    #[napi]
    pub async fn undo(&self, actor: Option<Value>) -> Result<Value> {
        let changeset = self.inner.clone();
        let actor = parse_actor(actor)?;
        let undo = run(move || match actor {
            Some(actor) => changeset.undo_as(&actor),
            None => changeset.undo(),
        });
        undo.await.map(|undo| json::undo(&undo))
    }

    #[napi]
    pub async fn discard(&self) -> Result<()> {
        let changeset = self.inner.clone();
        run(move || changeset.discard()).await
    }
}
