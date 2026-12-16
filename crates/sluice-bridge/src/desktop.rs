//! A distributor can pin the Portal and inference origins in the app. Unconfigured
//! builds keep using a separately managed bridge and its existing configuration.
use std::{io, path::PathBuf};

use tokio::runtime::Runtime;
use url::Url;

use crate::{AuthMode, BridgeConfig, BridgeState, router};

pub(crate) fn origin(value: &str) -> io::Result<String> {
    let url = Url::parse(value).map_err(io::Error::other)?;
    let local_test = cfg!(debug_assertions) && url.scheme() == "http" && url.host_str() == Some("127.0.0.1");
    if (url.scheme() != "https" && !local_test)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(io::Error::other(
            "Expected an HTTPS origin without credentials, path or query",
        ));
    }
    Ok(url.origin().ascii_serialization())
}

pub fn start(portal: Option<&str>, upstream: Option<&str>, data: Option<PathBuf>) -> io::Result<Option<Runtime>> {
    let (portal, upstream) = match (portal, upstream) {
        (None, None) => return Ok(None),
        (Some(portal), Some(upstream)) => (origin(portal)?, origin(upstream)?),
        _ => return Err(io::Error::other("Configure both Sluice service origins")),
    };
    let config = BridgeConfig {
        state_dir: data
            .ok_or_else(|| io::Error::other("No private application folder"))?
            .join("gateway"),
        sluice_url: upstream,
        portal_url: Some(portal),
        auth_mode: AuthMode::Portal,
        ..BridgeConfig::default()
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let listener = runtime.block_on(tokio::net::TcpListener::bind(&config.listen_addr))?;
    let state = BridgeState::new(config)?;
    runtime.spawn(async move {
        if let Err(error) = axum::serve(listener, router(state)).await {
            eprintln!("Sluice Gateway stopped: {error}");
            std::process::exit(1);
        }
    });
    Ok(Some(runtime))
}

#[test]
fn package_requires_a_trusted_pair_or_neither() {
    assert!(start(None, None, None).expect("external bridge").is_none());
    assert!(start(Some("https://portal.example"), None, None).is_err());
    for value in [
        "http://portal.example",
        "https://user@portal.example",
        "https://portal.example/path",
        "https://portal.example?x",
    ] {
        assert!(origin(value).is_err());
    }
    assert_eq!(
        origin("https://portal.example/").expect("origin"),
        "https://portal.example"
    );
}
