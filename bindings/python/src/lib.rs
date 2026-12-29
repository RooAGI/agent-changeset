//! Python binding. `agent_changeset/__init__.py` wraps this and documents it.

use agent_changeset as core;
use agent_changeset::json::{self, value};
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use serde_json::Value;

create_exception!(agent_changeset, ChangesetError, PyException, "An operation failed; `code` says how.");

fn fail(py: Python<'_>, error: core::Error) -> PyErr {
    let result = ChangesetError::new_err(error.to_string());
    let object = result.value(py);
    let set = object
        .setattr("code", error.code())
        .and_then(|()| object.setattr("paths", json::error_paths(&error).map(<[String]>::to_vec)));
    set.err().unwrap_or(result)
}

/// Runs an operation while other Python threads go on.
fn run<T: Send>(py: Python<'_>, work: impl FnOnce() -> core::Result<T> + Send) -> PyResult<T> {
    py.detach(work).map_err(|error| fail(py, error))
}

fn object<'py>(py: Python<'py>, value: Value) -> PyResult<Bound<'py, PyAny>> {
    py.import("json")?.call_method1("loads", (value.to_string(),))
}

/// Settings arrive as JSON, which refuses unknown names.
fn parse<T: serde::de::DeserializeOwned>(py: Python<'_>, text: &str) -> PyResult<T> {
    serde_json::from_str(text).map_err(|e| fail(py, core::Error::InvalidOptions(e.to_string())))
}

fn parse_actor(py: Python<'_>, text: Option<&str>) -> PyResult<Option<core::Actor>> {
    text.map(|text| parse(py, text)).transpose()
}

/// Path, expected SHA-256, contents, execute bit.
type Edit = (String, Option<String>, Option<Vec<u8>>, Option<bool>);

#[pyclass(frozen)]
struct Store {
    inner: core::Store,
}

#[pymethods]
impl Store {
    #[new]
    fn new(py: Python<'_>, options: &str) -> PyResult<Self> {
        let options: core::StoreOptions = parse(py, options)?;
        Ok(Store { inner: run(py, || core::Store::open(options))? })
    }

    #[getter]
    fn project_root(&self) -> String {
        self.inner.project_root().to_string_lossy().into_owned()
    }

    fn recovered<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        object(py, value(self.inner.recovered()))
    }

    #[pyo3(signature = (id, actor))]
    fn begin(&self, py: Python<'_>, id: &str, actor: Option<&str>) -> PyResult<Changeset> {
        let actor = parse_actor(py, actor)?;
        let inner = run(py, || match actor {
            Some(actor) => self.inner.begin_as(id, actor),
            None => self.inner.begin(id),
        })?;
        Ok(Changeset { inner })
    }

    fn get(&self, py: Python<'_>, id: &str) -> PyResult<Changeset> {
        Ok(Changeset { inner: run(py, || self.inner.get(id))? })
    }

    fn list<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        object(py, value(run(py, || self.inner.list())?))
    }

    fn history<'py>(&self, py: Python<'py>, query: &str) -> PyResult<Bound<'py, PyAny>> {
        let query: core::HistoryQuery = parse(py, query)?;
        object(py, value(run(py, || self.inner.history(&query))?))
    }

    fn history_diff(&self, py: Python<'_>, record: &str, path: &str) -> PyResult<String> {
        run(py, || self.inner.history_diff(record, path))
    }

    #[pyo3(signature = (edits, actor))]
    fn apply<'py>(&self, py: Python<'py>, edits: Vec<Edit>, actor: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
        let actor = parse_actor(py, actor)?;
        let edits: Vec<core::Edit> = edits
            .into_iter()
            .map(|(path, expected, bytes, executable)| core::Edit {
                path,
                expected: expected.map_or(core::Expected::Absent, core::Expected::Sha256),
                content: bytes.map_or(core::Content::Delete, |bytes| core::Content::Write { bytes, executable }),
            })
            .collect();
        let landing = run(py, || match &actor {
            Some(actor) => self.inner.apply_as(&edits, actor),
            None => self.inner.apply(&edits),
        })?;
        object(py, json::landing(&landing))
    }

    fn usage<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        object(py, json::usage(&run(py, || self.inner.usage())?))
    }

    fn collect_garbage(&self, py: Python<'_>) -> PyResult<()> {
        run(py, || self.inner.collect_garbage())
    }

    fn destroy(&self, py: Python<'_>, force: bool) -> PyResult<()> {
        let store = self.inner.clone();
        run(py, || store.destroy(force))
    }
}

#[pyclass(frozen)]
struct Changeset {
    inner: core::Changeset,
}

#[pymethods]
impl Changeset {
    #[getter]
    fn id(&self) -> &str {
        self.inner.id()
    }

    #[getter]
    fn root(&self) -> String {
        self.inner.root().to_string_lossy().into_owned()
    }

    fn info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        object(py, value(run(py, || self.inner.info())?))
    }

    fn capture<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        object(py, value(run(py, || self.inner.capture())?))
    }

    fn merge<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        object(py, json::merge(&run(py, || self.inner.merge())?))
    }

    fn link(&self, py: Python<'_>, folders: Vec<String>) -> PyResult<()> {
        run(py, || self.inner.link(&folders))
    }

    fn make_private(&self, py: Python<'_>, folders: Vec<String>) -> PyResult<()> {
        run(py, || self.inner.make_private(&folders))
    }

    fn merged<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        object(py, run(py, || self.inner.merged())?.map_or(Value::Null, |merged| json::merged(&merged)))
    }

    fn resolve<'py>(&self, py: Python<'py>, paths: Vec<String>) -> PyResult<Bound<'py, PyAny>> {
        object(py, value(run(py, || self.inner.resolve(&paths))?))
    }

    fn land<'py>(
        &self,
        py: Python<'py>,
        token: &str,
        approved: Vec<String>,
        allow_unrelated_changes: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let landing = run(py, || {
            let merged = self.inner.merged()?.filter(|merged| merged.token() == token);
            let options = core::LandOptions { approved, allow_unrelated_changes };
            self.inner.land(&merged.ok_or(core::Error::StaleMerge)?, options)
        })?;
        object(py, json::landing(&landing))
    }

    #[pyo3(signature = (actor))]
    fn undo<'py>(&self, py: Python<'py>, actor: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
        let actor = parse_actor(py, actor)?;
        let undo = run(py, || match &actor {
            Some(actor) => self.inner.undo_as(actor),
            None => self.inner.undo(),
        })?;
        object(py, json::undo(&undo))
    }

    fn discard(&self, py: Python<'_>) -> PyResult<()> {
        let changeset = self.inner.clone();
        run(py, || changeset.discard())
    }
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("ChangesetError", module.py().get_type::<ChangesetError>())?;
    module.add_class::<Store>()?;
    module.add_class::<Changeset>()
}
