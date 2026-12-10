//! Application state and business logic. Knows nothing about the UI.

/// The part of TDLib that `core` needs. Tests replace it with a mock.
pub trait Backend {
    fn version(&self) -> Result<String, BackendError>;
    fn commit_hash(&self) -> Result<String, BackendError>;
}

/// A backend failure described in text that is safe to show and to log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError(pub String);

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BackendError {}

/// What the application knows right after start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    Ready {
        version: String,
        commit_hash: Option<String>,
    },
    Failed(BackendError),
}

/// Asks TDLib who it is. A missing commit hash is not fatal.
pub fn start(backend: &impl Backend) -> Startup {
    match backend.version() {
        Ok(version) => Startup::Ready {
            version,
            commit_hash: backend.commit_hash().ok(),
        },
        Err(error) => Startup::Failed(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mock {
        version: Result<&'static str, &'static str>,
        commit: Result<&'static str, &'static str>,
    }

    fn convert(value: Result<&str, &str>) -> Result<String, BackendError> {
        value
            .map(str::to_owned)
            .map_err(|e| BackendError(e.to_owned()))
    }

    impl Backend for Mock {
        fn version(&self) -> Result<String, BackendError> {
            convert(self.version)
        }
        fn commit_hash(&self) -> Result<String, BackendError> {
            convert(self.commit)
        }
    }

    #[test]
    fn reports_version_and_commit() {
        let state = start(&Mock {
            version: Ok("1.8.70"),
            commit: Ok("abc"),
        });
        assert_eq!(
            state,
            Startup::Ready {
                version: "1.8.70".into(),
                commit_hash: Some("abc".into()),
            }
        );
    }

    #[test]
    fn missing_commit_is_not_fatal() {
        let state = start(&Mock {
            version: Ok("1.8.70"),
            commit: Err("no"),
        });
        assert!(matches!(
            state,
            Startup::Ready {
                commit_hash: None,
                ..
            }
        ));
    }

    #[test]
    fn version_failure_is_reported() {
        let state = start(&Mock {
            version: Err("boom"),
            commit: Ok("abc"),
        });
        assert_eq!(state, Startup::Failed(BackendError("boom".into())));
    }
}
