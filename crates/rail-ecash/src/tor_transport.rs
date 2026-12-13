//! The mint's web requests through Tor.
//!
//! The ecash library's own web client can't use a SOCKS proxy (and its HTTP
//! proxy option doesn't work in this version), so with Tor on the wallet
//! gives the library this transport instead: the same requests, sent with
//! the wallet's own HTTP client, which follows the wallet's route. With Tor
//! off the library's client is used exactly as before.

use std::time::Duration;

use async_trait::async_trait;
use cdk::nuts::AuthToken;
use cdk::wallet::HttpTransport as Transport;
use cdk_http_client::ws::{WsError, WsReceiver, WsSender};
use cdk_http_client::{HttpError, RawResponse};
use serde::de::DeserializeOwned;
use serde::Serialize;
use url::Url;

/// A request and its answer, over several hops.
const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone)]
pub(crate) struct TorTransport {
    http: reqwest::Client,
}

impl TorTransport {
    pub(crate) fn new() -> Result<Self, HttpError> {
        let http = sessions_tor::route::http(
            reqwest::Client::builder()
                // As the library's client: a mint that redirects is not followed.
                .redirect(reqwest::redirect::Policy::none())
                .timeout(TIMEOUT),
        )
        .build()
        .map_err(|e| HttpError::Build(e.to_string()))?;
        Ok(Self { http })
    }

    async fn send(&self, request: reqwest::RequestBuilder, auth: Option<AuthToken>) -> Result<RawResponse, HttpError> {
        let request = match auth {
            Some(auth) => request.header(auth.header_key(), auth.to_string()),
            None => request,
        };
        let response = request.send().await.map_err(failed)?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(failed)?;
        Ok(RawResponse::new(status, body.to_vec()))
    }
}

fn failed(e: reqwest::Error) -> HttpError {
    if e.is_timeout() {
        HttpError::Timeout
    } else {
        HttpError::Connection(e.to_string())
    }
}

#[async_trait]
impl Transport for TorTransport {
    /// The wallet opens the mint's websocket itself (`live.rs`, which
    /// follows the route). The library must not open one of its own beside
    /// it, which would not go through Tor.
    async fn ws_connect(&self, _url: &str, _headers: &[(&str, &str)]) -> Result<(WsSender, WsReceiver), WsError> {
        Err(WsError::NotSupported("the wallet keeps its own connection to the mint".into()))
    }

    /// The route is already this transport's proxy.
    fn with_proxy(&mut self, _proxy: Url, _host_matcher: Option<&str>, _accept_invalid_certs: bool) -> Result<(), HttpError> {
        Ok(())
    }

    async fn http_get<R>(&self, url: Url, auth: Option<AuthToken>) -> Result<R, HttpError>
    where
        R: DeserializeOwned,
    {
        self.http_get_raw(url, auth).await?.json_or_status_error()
    }

    async fn http_get_raw(&self, url: Url, auth: Option<AuthToken>) -> Result<RawResponse, HttpError> {
        self.send(self.http.get(url), auth).await
    }

    async fn http_post<P, R>(&self, url: Url, auth_token: Option<AuthToken>, payload: &P) -> Result<R, HttpError>
    where
        P: Serialize + Send + Sync,
        R: DeserializeOwned,
    {
        self.send(self.http.post(url).json(payload), auth_token).await?.json_or_status_error()
    }

    async fn http_post_form_raw<P>(&self, url: Url, auth_token: Option<AuthToken>, payload: &P) -> Result<RawResponse, HttpError>
    where
        P: Serialize + Send + Sync,
    {
        self.send(self.http.post(url).form(payload), auth_token).await
    }
}
