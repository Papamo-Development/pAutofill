use super::*;
use mailin::{Action, Handler, Response as Reply, Session, SessionBuilder, response};
use std::{
    fs::File,
    io::{self, BufReader as FileReader},
    net::IpAddr,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Semaphore,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, rustls::ServerConfig};

const MAX_MESSAGE: usize = 512 * 1024;
struct Envelope {
    app: App,
    allow_mail: bool,
    recipient: Option<String>,
    bytes: Vec<u8>,
    oversize: bool,
}
impl Handler for Envelope {
    fn mail(&mut self, _: IpAddr, _: &str, _: &str) -> Reply {
        self.recipient = None;
        if self.allow_mail {
            response::OK
        } else {
            Reply::custom(530, "STARTTLS required".into())
        }
    }
    fn rcpt(&mut self, to: &str) -> Reply {
        if !self.allow_mail {
            return Reply::custom(530, "STARTTLS required".into());
        }
        if self.recipient.is_some() {
            return Reply::custom(452, "One recipient per transaction".into());
        }
        let addr = to.to_ascii_lowercase();
        match self.app.db.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM aliases WHERE address=?)",
            [&addr],
            |r| r.get::<_, bool>(0),
        ) {
            Ok(true) => {
                self.recipient = Some(addr);
                response::OK
            }
            Ok(false) => response::NO_MAILBOX,
            Err(_) => response::INTERNAL_ERROR,
        }
    }
    fn data_start(&mut self, _: &str, _: &str, _: bool, to: &[String]) -> Reply {
        self.bytes.clear();
        self.oversize = false;
        if !self.allow_mail || to.len() != 1 || self.recipient.is_none() {
            return response::TRANSACTION_FAILED;
        }
        response::OK
    }
    fn data(&mut self, buf: &[u8]) -> io::Result<()> {
        if self.bytes.len() + buf.len() > MAX_MESSAGE {
            self.oversize = true
        }
        if !self.oversize {
            self.bytes.extend_from_slice(buf)
        }
        Ok(())
    }
    fn data_end(&mut self) -> Reply {
        let Some(addr) = self.recipient.take() else {
            return response::TRANSACTION_FAILED;
        };
        if self.oversize {
            return response::NO_STORAGE;
        }
        if let Some(event) = super::mail::parse(&std::mem::take(&mut self.bytes)) {
            let event = if event["kind"] == "setup-code" {
                #[cfg(feature = "hosted")]
                {
                    if let Some(proof) = self.app.hosted.proof(&addr, &event) {
                        let mut verified = event;
                        verified["proof"] = json!(proof);
                        verified
                    } else {
                        return response::OK;
                    }
                }
                #[cfg(not(feature = "hosted"))]
                {
                    return response::OK;
                }
            } else {
                event
            };
            let Ok(Some(route)) = super::delivery::Route::find(&self.app.db.lock(), &addr) else {
                return response::INTERNAL_ERROR;
            };
            let mut event = event;
            if let Some(inbox) = route.inbox {
                event["inbox"] = json!(inbox);
            }
            self.app.live.lock().deliver(&route.channel, event);
        }
        response::OK
    }
}
fn tls_config() -> anyhow::Result<Option<TlsAcceptor>> {
    let (cert, key) = match (env::var("SMTP_CERT").ok(), env::var("SMTP_KEY").ok()) {
        (None, None) => return Ok(None),
        (Some(c), Some(k)) => (c, k),
        _ => anyhow::bail!("Set both SMTP_CERT and SMTP_KEY"),
    };
    let certs = rustls_pemfile::certs(&mut FileReader::new(File::open(cert)?))
        .collect::<Result<Vec<_>, _>>()?;
    let key = rustls_pemfile::private_key(&mut FileReader::new(File::open(key)?))?
        .ok_or_else(|| anyhow::anyhow!("Missing SMTP private key"))?;
    let cfg = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    Ok(Some(TlsAcceptor::from(Arc::new(cfg))))
}
async fn dialogue<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: BufReader<S>,
    session: &mut Session<Envelope>,
    greet: bool,
) -> io::Result<Option<S>> {
    let mut line = Vec::new();
    let mut reply = Vec::new();
    if greet {
        session.greeting().write_to(&mut reply)?;
        stream.write_all(&reply).await?
    }
    loop {
        line.clear();
        let n = timeout(
            Duration::from_secs(30),
            (&mut stream).take(65537).read_until(b'\n', &mut line),
        )
        .await??;
        if n == 0 || n > 65536 {
            return Ok(None);
        }
        let res = session.process(&line);
        if res.action != Action::NoReply {
            reply.clear();
            res.write_to(&mut reply)?;
            stream.write_all(&reply).await?;
        }
        match res.action {
            Action::Close => return Ok(None),
            Action::UpgradeTls => return Ok(Some(stream.into_inner())),
            _ => {}
        }
    }
}
pub async fn serve(app: App) -> anyhow::Result<()> {
    let host: IpAddr = setting("SMTP_HOST", "127.0.0.1").parse()?;
    let tls = tls_config()?;
    anyhow::ensure!(
        host.is_loopback() || tls.is_some(),
        "Public SMTP requires STARTTLS credentials"
    );
    let listener = TcpListener::bind((host, setting("SMTP_PORT", "2525").parse::<u16>()?)).await?;
    let slots = Arc::new(Semaphore::new(32));
    loop {
        let permit = slots.clone().acquire_owned().await?;
        let (socket, peer) = listener.accept().await?;
        let app = app.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let session = async move {
                let new_session = |public_tls: bool| {
                    let mut builder = SessionBuilder::new(app.domain.clone());
                    if public_tls {
                        builder.enable_start_tls();
                    }
                    builder.build(
                        peer.ip(),
                        Envelope {
                            app: app.clone(),
                            allow_mail: !public_tls,
                            recipient: None,
                            bytes: Vec::new(),
                            oversize: false,
                        },
                    )
                };
                if let Some(raw) = dialogue(
                    BufReader::new(socket),
                    &mut new_session(tls.is_some()),
                    true,
                )
                .await?
                    && let Some(acceptor) = tls
                {
                    let secure = acceptor.accept(raw).await?;
                    dialogue(BufReader::new(secure), &mut new_session(false), false).await?;
                }
                Ok::<_, io::Error>(())
            };
            let _ = timeout(Duration::from_secs(300), session).await;
        });
    }
}
