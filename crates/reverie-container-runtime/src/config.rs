//! Operator-selected container model settings. No host discovery, builds or downloads.
use reverie_local_model::SamplingProfile;
use std::path::{Path, PathBuf};

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) struct Model {
    pub(crate) weights: String,
    pub(crate) alias: String,
    pub(crate) context: i64,
    pub(crate) projector: Option<String>,
    pub(crate) image_max_tokens: i64,
    pub(crate) sampling_profile: SamplingProfile,
    pub(crate) key: PathBuf,
    pub(crate) socket: PathBuf,
    pub(crate) port: u16,
    pub(crate) layers: String,
    cache: CacheType,
}

enum CacheType {
    F16,
    Q8,
}

impl CacheType {
    fn from_env() -> Result<Self> {
        match selected("REVERIE_LOCAL_MODEL_CACHE_TYPE")
            .as_deref()
            .unwrap_or("f16")
        {
            "f16" => Ok(Self::F16),
            "q8_0" => Ok(Self::Q8),
            _ => Err("model cache type must be f16 or q8_0".into()),
        }
    }

    fn as_str(&self) -> &'static str {
        match self {
            Self::F16 => "f16",
            Self::Q8 => "q8_0",
        }
    }
}

fn selected(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn model_integer(name: &str, default: i64) -> Result<i64> {
    match selected(name) {
        Some(text) => text
            .trim()
            .parse()
            .map_err(|_| format!("invalid integer for {name}").into()),
        None => Ok(default),
    }
}

fn regular_path(value: &str) -> Result<()> {
    if value.contains(['\n', '\r', '\0']) || !std::path::Path::new(value).is_absolute() {
        return Err("model paths must be absolute and contain no control characters".into());
    }
    if !std::fs::metadata(value)?.is_file() {
        return Err("model inputs must be existing regular files".into());
    }
    Ok(())
}

/// The CDI device of the model container, set only when the local model server runs in a container
/// of its own that the office starts (docs/container-gpu.md). The office container then requests
/// no GPU.
pub(crate) const MODEL_CONTAINER_GPU: &str = "REVERIE_MODEL_CONTAINER_GPU";
/// The private directory that the office and its model container share, and no laptop mounts.
pub(crate) const SHARED_DIRECTORY: &str = "REVERIE_MODEL_SHARED_DIR";

/// The key, the model socket the laptops use and the loopback relay port, which stay in the office
/// wherever the server runs.
struct Endpoint {
    key: PathBuf,
    socket: PathBuf,
    port: u16,
}

fn data() -> String {
    selected("REVERIE_DATA").unwrap_or_else(|| "/instances/default".into())
}

/// The configured model socket, without checking it.
fn configured_socket() -> PathBuf {
    selected("REVERIE_LOCAL_MODEL_SOCKET").map_or_else(
        || PathBuf::from(data()).join("runtime/model/default.sock"),
        PathBuf::from,
    )
}

impl Endpoint {
    fn from_env() -> Result<Self> {
        Ok(Self {
            key: selected("REVERIE_LOCAL_MODEL_KEY_FILE").map_or_else(
                || PathBuf::from(data()).join("runtime/model/api-key"),
                PathBuf::from,
            ),
            socket: configured_socket(),
            port: selected("REVERIE_LOCAL_MODEL_PORT")
                .unwrap_or_else(|| "8092".into())
                .parse()?,
        })
    }
}

/// A Unix socket path the kernel accepts, with room to spare.
fn socket_path(path: &Path) -> bool {
    path.is_absolute() && path.as_os_str().len() <= 100
}

/// The office's end of a local model whose server runs in the model container: the key it keeps,
/// the model socket it serves to the laptops and the loopback relay, and the directory it shares with the
/// model container. The model's own settings are the model container's to check.
pub(crate) struct Front {
    pub(crate) key: PathBuf,
    pub(crate) socket: PathBuf,
    pub(crate) shared: PathBuf,
}

impl Front {
    /// Some when this office has a local model and its server runs in the model container.
    pub(crate) fn from_env() -> Result<Option<Self>> {
        if selected(MODEL_CONTAINER_GPU).is_none() || selected("REVERIE_LOCAL_MODEL").is_none() {
            return Ok(None);
        }
        let Endpoint { key, socket, port } = Endpoint::from_env()?;
        let shared = shared_path().ok_or("model socket needs a parent directory")?;
        if port == 0
            || !key.is_absolute()
            || !socket_path(&socket)
            || !socket_path(&shared.join("model-control.sock"))
            || socket.starts_with(&shared)
            || socket
                .parent()
                .is_some_and(|laptops| shared.starts_with(laptops))
        {
            return Err("invalid model key, socket, port or shared directory".into());
        }
        Ok(Some(Self {
            key,
            socket,
            shared,
        }))
    }
}

/// The office has a local model at all. Nothing of it is checked here.
pub(crate) fn local_model() -> bool {
    selected("REVERIE_LOCAL_MODEL").is_some()
}

/// The office's local model server runs in the model container.
pub(crate) fn in_model_container() -> bool {
    local_model() && selected(MODEL_CONTAINER_GPU).is_some()
}

/// The model socket and the loopback relay port, when they can be told.
pub(crate) fn relay_endpoint() -> Option<(PathBuf, u16)> {
    Endpoint::from_env()
        .ok()
        .map(|endpoint| (endpoint.socket, endpoint.port))
}

/// The directory the office shares with its model container: as configured, or beside the
/// directory the laptops mount, never inside it. Checked by [`Front::from_env`].
pub(crate) fn shared_path() -> Option<PathBuf> {
    match selected(SHARED_DIRECTORY) {
        Some(path) => Some(PathBuf::from(path)),
        None => Some(
            configured_socket()
                .parent()?
                .parent()?
                .join("model-container"),
        ),
    }
}

/// The directory a model container shares with its office.
pub(crate) fn shared_directory() -> Result<PathBuf> {
    let shared = PathBuf::from(
        selected(SHARED_DIRECTORY).ok_or("a model container needs its shared directory")?,
    );
    if !socket_path(&shared.join("model-control.sock")) {
        return Err("the shared model directory must be a short absolute path".into());
    }
    Ok(shared)
}

impl Model {
    pub(crate) fn from_env() -> Result<Option<Self>> {
        let Some(model) = selected("REVERIE_LOCAL_MODEL") else {
            return Ok(None);
        };
        let Endpoint { key, socket, port } = Endpoint::from_env()?;
        let model = Self {
            weights: model,
            alias: selected("REVERIE_LOCAL_MODEL_ALIAS").unwrap_or_else(|| "local-model".into()),
            context: model_integer("REVERIE_LOCAL_MODEL_CONTEXT", 32768)?,
            projector: selected("REVERIE_LOCAL_MODEL_MMPROJ"),
            image_max_tokens: model_integer("REVERIE_LOCAL_MODEL_IMAGE_MAX_TOKENS", 2048)?,
            sampling_profile: selected("REVERIE_LOCAL_MODEL_SAMPLING_PROFILE")
                .as_deref()
                .unwrap_or("server-default")
                .parse()
                .map_err(|error: reverie_local_model::Error| error.to_string())?,
            key,
            socket,
            port,
            layers: selected("REVERIE_LOCAL_MODEL_GPU_LAYERS").unwrap_or_else(|| "all".into()),
            cache: CacheType::from_env()?,
        };
        model.validate()?;
        Ok(Some(model))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        regular_path(&self.weights)?;
        if let Some(projector) = &self.projector {
            regular_path(projector)?;
        }
        let alias = &self.alias;
        if alias.is_empty()
            || alias.len() > 100
            || !alias.as_bytes()[0].is_ascii_alphanumeric()
            || !alias
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        {
            return Err("model alias must be a simple name".into());
        }
        if !(512..=262144).contains(&self.context)
            || !(128..=8192).contains(&self.image_max_tokens)
            || self.port == 0
            || !self.key.is_absolute()
            || !socket_path(&self.socket)
            || (self.layers != "all"
                && (self.layers.is_empty()
                    || !self.layers.bytes().all(|byte| byte.is_ascii_digit())))
        {
            return Err("invalid model context, image budget, port, key path or GPU layers".into());
        }
        Ok(())
    }

    pub(crate) fn cache_type(&self) -> &'static str {
        self.cache.as_str()
    }
}
