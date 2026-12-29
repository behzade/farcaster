pub(crate) mod assets;
pub(crate) mod checkout_diff;
pub(crate) mod composer;
pub(crate) mod header;
mod highlight;
pub(crate) mod overlays;
pub(crate) mod theme;
pub(crate) mod transcript;

#[derive(Clone, Copy)]
pub(crate) struct ConnectionStatus<'a> {
    pub(crate) pairing: &'a crate::app::PairingStatus,
    pub(crate) connected: bool,
    pub(crate) connecting: bool,
    pub(crate) error: Option<&'a str>,
}
