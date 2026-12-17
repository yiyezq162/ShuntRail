pub mod cookie;
pub mod focus;
pub mod notify;
pub mod profile;
pub mod secret;

use serde::Serialize;
use zeroize::Zeroizing;

use crate::Result;

pub const LOGIN_PROFILE_ID: [u8; 16] = [
    0x58, 0x94, 0x6f, 0xc3, 0x4e, 0x17, 0x4f, 0x65, 0xa7, 0x19, 0x41, 0x2b, 0x4b, 0x01, 0x99, 0x35,
];
pub const PAY_PROFILE_ID: [u8; 16] = [
    0x30, 0xb6, 0xdd, 0xbb, 0xa4, 0x32, 0x46, 0x74, 0x93, 0x2e, 0x05, 0x48, 0xcf, 0x90, 0xb5, 0x6a,
];
pub const SHARED_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";

pub enum ProfileKind {
    Login,
    Pay,
}

impl ProfileKind {
    fn id(self) -> [u8; 16] {
        match self {
            Self::Login => LOGIN_PROFILE_ID,
            Self::Pay => PAY_PROFILE_ID,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RedactedCookieSummary {
    pub name: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub http_only: bool,
    pub secure: bool,
    pub same_site: Option<String>,
    pub has_expiry: bool,
}

#[derive(Serialize)]
pub struct OsProfileSupport {
    pub platform: &'static str,
    pub version: Option<String>,
    pub minimum_major: u32,
    pub supported: bool,
}

pub trait SecretStore {
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn get(&self, account: &str) -> Result<Zeroizing<String>>;
    fn delete(&self, account: &str) -> Result<()>;
    fn backend_name(&self) -> &'static str;
}
