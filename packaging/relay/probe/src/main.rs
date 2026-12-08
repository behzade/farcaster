use std::{env, error::Error, fs, time::Duration};

use futures_util::{SinkExt, StreamExt};
use iroh_base::{RelayUrl, SecretKey};
use iroh_dns::dns::DnsResolver;
use iroh_relay::{
    client::ClientBuilder,
    protos::relay::{ClientToRelayMsg, Datagrams, RelayToClientMsg},
    tls::{CaTlsConfig, default_provider},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [directory, operation, ..] = args.as_slice() else {
        return Err("expected key directory and operation".into());
    };
    let key = |name| -> Result<SecretKey, Box<dyn Error>> {
        let bytes = fs::read(std::path::Path::new(directory).join(name))?;
        Ok(SecretKey::from_bytes(bytes.as_slice().try_into()?))
    };
    let sender = key("sender.key")?;
    let receiver = key("receiver.key")?;
    match (operation.as_str(), args.get(2)) {
        ("ids", None) => println!("{}\n{}", sender.public(), receiver.public()),
        ("verify", Some(url)) => {
            let url: RelayUrl = url.parse()?;
            if url.scheme() != "https" {
                return Err("relay HTTPS URL required".into());
            }
            tokio::time::timeout(Duration::from_secs(12), async {
                let ca = std::path::Path::new(directory).join("ca.der");
                let roots = match fs::read(ca) {
                    Ok(bytes) => CaTlsConfig::default().with_extra_roots([bytes.into()]),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => CaTlsConfig::default(),
                    Err(e) => return Err(e.into()),
                };
                let tls = roots.client_config(default_provider())?;
                let connect = |key| {
                    ClientBuilder::new(url.clone(), key, DnsResolver::new())
                        .tls_client_config(tls.clone())
                };
                let source = sender.public();
                let destination = receiver.public();
                let mut rx = connect(receiver).connect().await?;
                let mut tx = connect(sender).connect().await?;
                let payload = Datagrams::from(b"farcaster health check");
                tx.send(ClientToRelayMsg::Datagrams {
                    dst_endpoint_id: destination,
                    datagrams: payload.clone(),
                })
                .await?;
                while let Some(message) = rx.next().await {
                    if let RelayToClientMsg::Datagrams {
                        remote_endpoint_id,
                        datagrams,
                    } = message?
                        && remote_endpoint_id == source
                        && datagrams == payload
                    {
                        return Ok(());
                    }
                }
                Err::<(), Box<dyn Error>>("relay disconnected before delivery".into())
            })
            .await??;
        }
        _ => return Err("expected ids or verify URL".into()),
    }
    Ok(())
}
