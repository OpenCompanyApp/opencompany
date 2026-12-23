//! A PostgreSQL LISTEN session. Laravel's pooled connections discard
//! notifications, so realtime wakeups hold one connection of Laravel's own driver.

use std::{fmt, path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use futures_util::{Stream, StreamExt, stream::poll_fn};
use laravel::{Result, config::database::SslMode};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore,
    SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};
use tokio_postgres::{
    AsyncMessage, Client, Config, NoTls, Socket,
    tls::{MakeTlsConnect, TlsConnect},
};
use tokio_postgres_rustls::MakeRustlsConnect;
use url::Url;

type Messages = Pin<Box<dyn Stream<Item = Result<AsyncMessage, tokio_postgres::Error>> + Send>>;

/// One dedicated session subscribed to one channel. PostgreSQL delivers a
/// notification only after the sending transaction commits.
pub struct Listener {
    messages: Messages,
    /// The server ends the session when its client handle is dropped.
    _client: Client,
}

impl Listener {
    /// Connect with the database URL that Laravel uses, including its TLS
    /// parameters, and subscribe before returning.
    pub async fn connect(database: &Url, channel: &'static str) -> Result<Self> {
        let tls = Tls::from_url(database)?;
        let mut address = database.clone();
        address.set_query(None);
        let mut config: Config = address.as_str().parse()?;
        config
            .application_name("avok-listener")
            .connect_timeout(Duration::from_secs(30))
            .keepalives_idle(Duration::from_secs(60))
            .ssl_mode(match tls.mode {
                SslMode::Disable => tokio_postgres::config::SslMode::Disable,
                SslMode::Prefer => tokio_postgres::config::SslMode::Prefer,
                _ => tokio_postgres::config::SslMode::Require,
            });
        if tls.mode == SslMode::Disable {
            subscribe(&config, NoTls, channel).await
        } else {
            subscribe(&config, MakeRustlsConnect::new(tls.client()?), channel).await
        }
    }

    /// Wait for the next notification payload. None means the session ended.
    pub async fn recv(&mut self) -> Option<String> {
        loop {
            match self.messages.next().await? {
                Ok(AsyncMessage::Notification(notification)) => {
                    return Some(notification.payload().to_owned());
                }
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }
}

/// Drive the connection while LISTEN runs, then keep it as the message stream.
async fn subscribe<T>(config: &Config, tls: T, channel: &'static str) -> Result<Listener>
where
    T: MakeTlsConnect<Socket, Stream: Send + 'static>,
    T::TlsConnect: TlsConnect<Socket, Future: Send>,
{
    let (client, mut connection) = config.connect(tls).await?;
    let mut messages: Messages = Box::pin(poll_fn(move |context| connection.poll_message(context)));
    {
        let sql = format!("LISTEN {channel}");
        let mut listen = std::pin::pin!(client.batch_execute(&sql));
        loop {
            tokio::select! {
                result = &mut listen => break result?,
                message = messages.next() => match message {
                    Some(message) => { message?; }
                    None => return Err(laravel::Error::msg("The LISTEN session closed.")),
                },
            }
        }
    }
    Ok(Listener {
        messages,
        _client: client,
    })
}

/// The URL's TLS parameters, with the same meaning as in Laravel's pool.
struct Tls {
    mode: SslMode,
    root_certificate: Option<PathBuf>,
    client_certificate: Option<PathBuf>,
    client_key: Option<PathBuf>,
}

impl Tls {
    fn from_url(database: &Url) -> Result<Self> {
        let parameter = |name| {
            database
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let root = parameter("sslrootcert");
        let system_roots = root.as_deref() == Some("system");
        Ok(Self {
            mode: match parameter("sslmode") {
                Some(mode) => mode.parse()?,
                None if system_roots => SslMode::VerifyFull,
                None => SslMode::Prefer,
            },
            root_certificate: root.filter(|_| !system_roots).map(Into::into),
            client_certificate: parameter("sslcert").map(Into::into),
            client_key: parameter("sslkey").map(Into::into),
        })
    }

    fn client(&self) -> Result<ClientConfig> {
        laravel_core::tls::install_crypto_provider();
        let provider = CryptoProvider::get_default()
            .cloned()
            .ok_or_else(|| laravel::Error::msg("No TLS crypto provider is installed."))?;
        let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()?;
        let builder = if self.mode == SslMode::VerifyFull {
            builder.with_root_certificates(self.roots()?)
        } else {
            let chain = if self.mode == SslMode::VerifyCa {
                let roots = Arc::new(self.roots()?);
                Some(
                    WebPkiServerVerifier::builder_with_provider(roots, Arc::clone(&provider))
                        .build()?,
                )
            } else {
                None
            };
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(PartialVerifier { provider, chain }))
        };
        Ok(match (&self.client_certificate, &self.client_key) {
            (Some(certificate), Some(key)) => builder.with_client_auth_cert(
                CertificateDer::pem_file_iter(certificate)?.collect::<Result<_, _>>()?,
                PrivateKeyDer::from_pem_file(key)?,
            )?,
            _ => builder.with_no_client_auth(),
        })
    }

    fn roots(&self) -> Result<RootCertStore> {
        let mut roots = RootCertStore::empty();
        if let Some(path) = &self.root_certificate {
            for certificate in CertificateDer::pem_file_iter(path)? {
                roots.add(certificate?)?;
            }
        } else {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        }
        Ok(roots)
    }
}

/// `verify-ca` checks the chain but not the host name. `prefer` and `require`
/// encrypt without authenticating the server, as libpq defines them.
struct PartialVerifier {
    provider: Arc<CryptoProvider>,
    chain: Option<Arc<WebPkiServerVerifier>>,
}

impl fmt::Debug for PartialVerifier {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PartialVerifier").finish_non_exhaustive()
    }
}

impl ServerCertVerifier for PartialVerifier {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let Some(chain) = &self.chain else {
            return Ok(ServerCertVerified::assertion());
        };
        match chain.verify_server_cert(certificate, intermediates, name, ocsp, now) {
            Err(TlsError::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            result => result,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
