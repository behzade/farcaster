use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    pin::Pin,
};

use iroh::dns::{BoxIter, DnsError, Resolver, TxtRecordData};
use n0_error::{AnyError, e};

type Lookup<T> = Pin<Box<dyn Future<Output = Result<BoxIter<T>, DnsError>> + Send>>;

#[derive(Debug)]
pub(super) struct SystemResolver;

impl Resolver for SystemResolver {
    fn lookup_ipv4(&self, host: String) -> Lookup<Ipv4Addr> {
        Box::pin(lookup(host, |address| match address {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        }))
    }

    fn lookup_ipv6(&self, host: String) -> Lookup<Ipv6Addr> {
        Box::pin(lookup(host, |address| match address {
            IpAddr::V6(address) => Some(address),
            IpAddr::V4(_) => None,
        }))
    }

    fn lookup_txt(&self, _host: String) -> Lookup<TxtRecordData> {
        // Session endpoints use configured relay URLs and do not do DNS peer discovery.
        Box::pin(async { Err(e!(DnsError::NoResponse)) })
    }

    fn clear_cache(&self) {}

    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(Self)
    }
}

async fn lookup<T: Send + 'static>(
    host: String,
    select: fn(IpAddr) -> Option<T>,
) -> Result<BoxIter<T>, DnsError> {
    // getaddrinfo uses Android's network resolver, including Private DNS and VPN DNS.
    let addresses = tokio::net::lookup_host((host, 0))
        .await
        .map_err(|error| e!(DnsError::Resolve, AnyError::from_std(error)))?;
    Ok(Box::new(
        addresses.filter_map(move |address| select(address.ip())),
    ))
}
