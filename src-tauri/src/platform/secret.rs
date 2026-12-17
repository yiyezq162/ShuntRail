use std::time::{Instant, SystemTime, UNIX_EPOCH};

use core_engine::{Storage, StorageError};
use core_model::{NotifySecrets, NotifySecretsStatus, NotifySettings};
use keyring::Entry;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::SecretStore;
use crate::{ProbeError, Result};

pub struct KeyringSecretStore;

impl KeyringSecretStore {
    fn entry(account: &str) -> Result<Entry> {
        #[cfg(not(target_os = "windows"))]
        let entry = Entry::new("com.shuntrail.app", account);
        #[cfg(target_os = "windows")]
        let entry = (|| {
            Entry::store_status()
                .as_ref()
                .map_err(|_| keyring::Error::NoDefaultStore)?;
            // The v1 wrapper initializes the native store. Its inner API supports local
            // persistence (CRED_PERSIST_LOCAL_MACHINE) using the same credential target.
            let inner = keyring_core::Entry::new_with_modifiers(
                "com.shuntrail.app",
                account,
                &std::collections::HashMap::from([("persistence", "local")]),
            )?;
            match inner.get_attributes() {
                Ok(attributes)
                    if attributes
                        .get("persistence")
                        .is_some_and(|value| value != "Local") =>
                {
                    let secret = Zeroizing::new(inner.get_secret()?);
                    inner.set_secret(&secret)?;
                }
                Ok(_) | Err(keyring::Error::NoEntry) => {}
                Err(error) => return Err(error),
            }
            Ok(Entry { inner })
        })();
        entry.map_err(|_| ProbeError("Could not open the OS credential store."))
    }
}

impl SecretStore for KeyringSecretStore {
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        Self::entry(account)?
            .set_password(secret)
            .map_err(|_| ProbeError("Credential store write failed."))
    }

    fn get(&self, account: &str) -> Result<Zeroizing<String>> {
        Self::entry(account)?
            .get_password()
            .map(Zeroizing::new)
            .map_err(|_| ProbeError("Credential store read failed."))
    }

    fn delete(&self, account: &str) -> Result<()> {
        Self::entry(account)?
            .delete_credential()
            .map_err(|_| ProbeError("Credential store probe cleanup failed."))
    }

    fn backend_name(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            "Apple Keychain"
        } else if cfg!(target_os = "windows") {
            "Windows Credential Manager"
        } else {
            "OS credential store"
        }
    }
}

#[derive(Serialize)]
pub struct KeychainReport {
    backend: &'static str,
    status: &'static str,
    elapsed_ms: u128,
}

pub fn run_keychain_roundtrip_probe() -> Result<KeychainReport> {
    let start = Instant::now();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ProbeError("Could not create a temporary probe account."))?
        .as_nanos();
    let account = format!("phase0-probe-{}-{nonce}", std::process::id());
    let expected = Zeroizing::new(format!("phase0-roundtrip-{nonce}"));
    let store = KeyringSecretStore;

    store.set(&account, &expected)?;
    let actual = store.get(&account);
    store.delete(&account)?;

    if *actual? != *expected {
        return Err(ProbeError(
            "Credential store round trip returned a different value.",
        ));
    }

    Ok(KeychainReport {
        backend: store.backend_name(),
        status: "passed",
        elapsed_ms: start.elapsed().as_millis(),
    })
}

const ALIPAY_ACCOUNT: &str = "alipay_account";
const ALIPAY_PASSWORD: &str = "alipay_pay_password";
const ALIPAY_CREDENTIALS: &str = "alipay_credentials_v2";
static PAY_CREDENTIALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn validate_pay_password(password: &str) -> Result<()> {
    if password.len() != 6 || !password.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ProbeError("支付宝支付密码必须为 6 位纯数字（非登录密码）"));
    }
    Ok(())
}

fn mask_alipay_account(raw: &str) -> String {
    if let Some((local, domain)) = raw.rsplit_once('@')
        && !local.is_empty()
        && !domain.is_empty()
        && !local.contains('@')
    {
        let take = local.chars().count().saturating_sub(1).min(2);
        return format!(
            "{}***@{domain}",
            local.chars().take(take).collect::<String>()
        );
    }
    if raw.len() == 11 && raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return format!("{}****{}", &raw[..3], &raw[7..]);
    }
    let length = raw.chars().count();
    if length <= 2 {
        return "***".into();
    }
    format!(
        "{}***{}",
        raw.chars().next().unwrap_or_default(),
        raw.chars().last().unwrap_or_default()
    )
}

fn read_optional(entry: &Entry) -> Result<Option<Zeroizing<String>>> {
    match entry.get_password() {
        Ok(value) => Ok(Some(Zeroizing::new(value))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err(ProbeError("无法读取系统支付凭据")),
    }
}

fn delete_optional(entry: &Entry) -> Result<()> {
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(ProbeError("无法删除系统支付凭据")),
    }
}

trait PayKeyring {
    fn read_slot(&self, slot: &str) -> Result<Option<Zeroizing<String>>>;
    fn write_slot(&self, slot: &str, secret: &str) -> Result<()>;
    fn delete_slot(&self, slot: &str) -> Result<()>;
}

impl PayKeyring for KeyringSecretStore {
    fn read_slot(&self, slot: &str) -> Result<Option<Zeroizing<String>>> {
        read_optional(&Self::entry(slot)?)
    }

    fn write_slot(&self, slot: &str, secret: &str) -> Result<()> {
        self.set(slot, secret)
            .map_err(|_| ProbeError("无法保存支付宝凭据"))
    }

    fn delete_slot(&self, slot: &str) -> Result<()> {
        delete_optional(&Self::entry(slot)?)
    }
}

#[derive(Serialize, Deserialize)]
struct PayCredentials {
    #[serde(with = "secret_string")]
    account: Zeroizing<String>,
    #[serde(with = "secret_string")]
    pay_password: Zeroizing<String>,
}

mod secret_string {
    use serde::{Deserialize, Deserializer, Serializer};
    use zeroize::Zeroizing;

    pub fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Zeroizing<String>, D::Error> {
        String::deserialize(deserializer).map(Zeroizing::new)
    }
}

fn delete_legacy_pay_slots(store: &impl PayKeyring) -> Result<()> {
    let password = store.delete_slot(ALIPAY_PASSWORD);
    let account = store.delete_slot(ALIPAY_ACCOUNT);
    password.and(account)
}

fn write_pay_credentials(store: &impl PayKeyring, credentials: &PayCredentials) -> Result<()> {
    let encoded = Zeroizing::new(
        serde_json::to_string(credentials).map_err(|_| ProbeError("无法编码支付宝凭据"))?,
    );
    store.write_slot(ALIPAY_CREDENTIALS, &encoded)?;
    delete_legacy_pay_slots(store)
}

fn read_pay_credentials(store: &impl PayKeyring) -> Result<PayCredentials> {
    if let Some(encoded) = store.read_slot(ALIPAY_CREDENTIALS)? {
        return serde_json::from_str(&encoded)
            .map_err(|_| ProbeError("支付宝凭据格式无效，请重新保存"));
    }
    let credentials = PayCredentials {
        account: store.read_slot(ALIPAY_ACCOUNT)?.unwrap_or_default(),
        pay_password: store.read_slot(ALIPAY_PASSWORD)?.unwrap_or_default(),
    };
    if !credentials.account.trim().is_empty()
        && validate_pay_password(&credentials.pay_password).is_ok()
    {
        write_pay_credentials(store, &credentials)?;
    }
    Ok(credentials)
}

impl KeyringSecretStore {
    pub fn save_pay_credentials(
        &self,
        account: Zeroizing<String>,
        password: Zeroizing<String>,
    ) -> Result<()> {
        validate_pay_password(&password)?;
        let account = Zeroizing::new(account.trim().to_owned());
        if account.is_empty() || account.chars().any(char::is_whitespace) || account.len() > 254 {
            return Err(ProbeError("请输入有效的支付宝账号"));
        }
        let _guard = PAY_CREDENTIALS.lock().expect("credential lock");
        write_pay_credentials(
            self,
            &PayCredentials {
                account,
                pay_password: password,
            },
        )
    }

    pub fn load_pay_credentials(&self) -> Result<(Zeroizing<String>, Zeroizing<String>)> {
        let _guard = PAY_CREDENTIALS.lock().expect("credential lock");
        let PayCredentials {
            account,
            pay_password,
        } = read_pay_credentials(self)?;
        if account.trim().is_empty() {
            return Err(ProbeError("系统凭据库缺少支付宝账号"));
        }
        validate_pay_password(&pay_password)?;
        Ok((account, pay_password))
    }

    pub fn load_pay_password(&self) -> Result<Zeroizing<String>> {
        let _guard = PAY_CREDENTIALS.lock().expect("credential lock");
        let credentials = read_pay_credentials(self)?;
        validate_pay_password(&credentials.pay_password)?;
        Ok(credentials.pay_password)
    }

    pub fn credentials_status(&self) -> Result<core_model::PayCredentialsStatus> {
        let _guard = PAY_CREDENTIALS.lock().expect("credential lock");
        let credentials = read_pay_credentials(self)?;
        let masked = (!credentials.account.trim().is_empty())
            .then(|| mask_alipay_account(&credentials.account));
        let has_password = validate_pay_password(&credentials.pay_password).is_ok();
        Ok(core_model::PayCredentialsStatus {
            backend: self.backend_name().into(),
            has_account: masked.is_some(),
            account_masked: masked,
            has_pay_password: has_password,
        })
    }

    pub fn delete_pay_credentials(&self) -> Result<()> {
        let _guard = PAY_CREDENTIALS.lock().expect("credential lock");
        delete_legacy_pay_slots(self)?;
        self.delete_slot(ALIPAY_CREDENTIALS)
    }
}

const BARK_KEY: &str = "notify_bark_key";
const WEBHOOK_URL: &str = "notify_webhook_url";
const WECHAT_TOKEN: &str = "notify_wechat_token";
const SMTP_PASSWORD: &str = "notify_smtp_password";

trait NotifyKeyring {
    fn read(&self, slot: &str) -> Result<Option<Zeroizing<String>>>;
    fn write(&self, slot: &str, secret: &str) -> Result<()>;
}

impl NotifyKeyring for KeyringSecretStore {
    fn read(&self, slot: &str) -> Result<Option<Zeroizing<String>>> {
        read_optional(&Self::entry(slot)?).map_err(|_| ProbeError("无法读取系统通知凭据"))
    }

    fn write(&self, slot: &str, secret: &str) -> Result<()> {
        self.set(slot, secret)
            .map_err(|_| ProbeError("无法保存系统通知凭据"))
    }
}

fn save_notify_secrets(
    store: &impl NotifyKeyring,
    secrets: &NotifySecrets,
    legacy: bool,
) -> Result<()> {
    for (slot, secret) in [
        (BARK_KEY, &secrets.bark_key),
        (WEBHOOK_URL, &secrets.webhook_url),
        (WECHAT_TOKEN, &secrets.wechat_token),
        (SMTP_PASSWORD, &secrets.smtp_password),
    ] {
        if !secret.is_empty() && (!legacy || store.read(slot)?.is_none_or(|saved| saved.is_empty()))
        {
            store.write(slot, secret)?;
        }
    }
    Ok(())
}

fn migrate_notify_settings(
    storage: &Storage,
    store: &impl NotifyKeyring,
) -> core_engine::Result<NotifySettings> {
    let mut settings = storage.get_notify_settings()?;
    let secrets = settings.take_secrets();
    if [
        &secrets.bark_key,
        &secrets.webhook_url,
        &secrets.wechat_token,
        &secrets.smtp_password,
    ]
    .iter()
    .any(|secret| !secret.is_empty())
    {
        save_notify_secrets(store, &secrets, true)
            .map_err(|error| StorageError::Conflict(error.0))?;
        storage.scrub_legacy_notify_settings(&settings)?;
    }
    Ok(settings)
}

impl KeyringSecretStore {
    pub fn migrate_notify_settings(
        &self,
        storage: &Storage,
    ) -> core_engine::Result<NotifySettings> {
        migrate_notify_settings(storage, self)
    }

    pub fn save_notify_secrets(&self, secrets: &NotifySecrets) -> Result<()> {
        save_notify_secrets(self, secrets, false)
    }

    pub fn notify_secrets_status(&self) -> Result<NotifySecretsStatus> {
        let saved = |slot| {
            self.read(slot)
                .map(|entry| entry.is_some_and(|value| !value.is_empty()))
        };
        Ok(NotifySecretsStatus {
            bark_key_saved: saved(BARK_KEY)?,
            webhook_url_saved: saved(WEBHOOK_URL)?,
            wechat_token_saved: saved(WECHAT_TOKEN)?,
            smtp_password_saved: saved(SMTP_PASSWORD)?,
        })
    }

    pub fn clear_notify_secret(&self, channel: &str) -> Result<()> {
        let slot = match channel {
            "bark" => BARK_KEY,
            "webhook" => WEBHOOK_URL,
            "wechat_push" => WECHAT_TOKEN,
            "smtp" => SMTP_PASSWORD,
            _ => return Err(ProbeError("未知通知渠道")),
        };
        delete_optional(&Self::entry(slot)?).map_err(|_| ProbeError("无法删除系统通知凭据"))
    }

    pub fn hydrate_notify_secrets(&self, secrets: &mut NotifySecrets, settings: &NotifySettings) {
        for (slot, enabled, secret) in [
            (BARK_KEY, settings.bark.enabled, &mut secrets.bark_key),
            (
                WEBHOOK_URL,
                settings.webhook.enabled,
                &mut secrets.webhook_url,
            ),
            (
                WECHAT_TOKEN,
                settings.wechat_push.enabled,
                &mut secrets.wechat_token,
            ),
            (
                SMTP_PASSWORD,
                settings.smtp.enabled,
                &mut secrets.smtp_password,
            ),
        ] {
            if enabled
                && secret.is_empty()
                && let Ok(Some(saved)) = self.read(slot)
            {
                *secret = saved;
            }
        }
    }
}

#[cfg(test)]
mod pay_tests {
    use super::*;

    #[test]
    fn only_six_ascii_digits_are_valid() {
        assert!(validate_pay_password("234516").is_ok());
        for invalid in ["", "12345", "1234567", " 12345", "123a56", "１２３４５６"] {
            assert!(validate_pay_password(invalid).is_err());
        }
    }

    #[test]
    fn status_contains_only_the_masked_account_and_presence_flags() {
        for (account, expected) in [
            ("13912345678", "139****5678"),
            ("abc@example.com", "ab***@example.com"),
            ("a@example.com", "***@example.com"),
            ("例测试户", "例***户"),
            ("ab", "***"),
        ] {
            let status = core_model::PayCredentialsStatus {
                backend: "test".to_owned(),
                has_account: true,
                account_masked: Some(mask_alipay_account(account)),
                has_pay_password: true,
            };
            assert_eq!(status.account_masked.as_deref(), Some(expected));
            let rendered = [
                serde_json::to_string(&status).unwrap(),
                format!("{status:?}"),
            ];
            for output in rendered {
                if account != "ab" {
                    assert!(!output.contains(account));
                }
                assert!(!output.contains("234516"));
            }
        }
    }
}

#[cfg(test)]
mod keyring_tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    #[derive(Default)]
    struct MemoryKeyring(RefCell<HashMap<String, Zeroizing<String>>>);

    impl NotifyKeyring for MemoryKeyring {
        fn read(&self, slot: &str) -> Result<Option<Zeroizing<String>>> {
            Ok(self.0.borrow().get(slot).cloned())
        }

        fn write(&self, slot: &str, secret: &str) -> Result<()> {
            self.0
                .borrow_mut()
                .insert(slot.to_owned(), Zeroizing::new(secret.to_owned()));
            Ok(())
        }
    }

    impl PayKeyring for MemoryKeyring {
        fn read_slot(&self, slot: &str) -> Result<Option<Zeroizing<String>>> {
            self.read(slot)
        }

        fn write_slot(&self, slot: &str, secret: &str) -> Result<()> {
            self.write(slot, secret)
        }

        fn delete_slot(&self, slot: &str) -> Result<()> {
            self.0.borrow_mut().remove(slot);
            Ok(())
        }
    }

    #[test]
    fn payment_credentials_roundtrip_in_one_entry() {
        let keyring = MemoryKeyring::default();
        let credentials = PayCredentials {
            account: Zeroizing::new("fixture+escaped\"@example.test".into()),
            pay_password: Zeroizing::new("234516".into()),
        };
        write_pay_credentials(&keyring, &credentials).unwrap();
        assert_eq!(keyring.0.borrow().len(), 1);
        assert!(keyring.0.borrow().contains_key(ALIPAY_CREDENTIALS));
        let restored = read_pay_credentials(&keyring).unwrap();
        assert!(*restored.account == *credentials.account);
        assert!(*restored.pay_password == *credentials.pay_password);
    }

    #[test]
    fn legacy_payment_credentials_migrate_after_both_values_are_available() {
        let keyring = MemoryKeyring::default();
        keyring
            .write_slot(ALIPAY_ACCOUNT, "legacy@example.test")
            .unwrap();
        let partial = read_pay_credentials(&keyring).unwrap();
        assert!(partial.pay_password.is_empty());
        assert!(!keyring.0.borrow().contains_key(ALIPAY_CREDENTIALS));
        keyring.write_slot(ALIPAY_PASSWORD, "234516").unwrap();
        let migrated = read_pay_credentials(&keyring).unwrap();
        assert!(&*migrated.account == "legacy@example.test");
        assert!(&*migrated.pay_password == "234516");
        assert_eq!(keyring.0.borrow().len(), 1);
        assert!(keyring.0.borrow().contains_key(ALIPAY_CREDENTIALS));
        keyring
            .write_slot(ALIPAY_ACCOUNT, "old@example.test")
            .unwrap();
        assert!(&*read_pay_credentials(&keyring).unwrap().account == "legacy@example.test");
    }

    #[test]
    fn legacy_notification_settings_move_to_keyring_and_are_scrubbed_in_sqlite() {
        let storage = Storage::open(":memory:").unwrap();
        let keyring = MemoryKeyring::default();
        let mut legacy = NotifySettings::default();
        legacy.bark.device_key = "fixture-legacy-bark".into();
        legacy.webhook.url = "https://example.test/fixture-legacy-webhook".into();
        legacy.wechat_push.token = "fixture-legacy-wechat".into();
        legacy.smtp.password = "fixture-legacy-smtp".into();
        storage
            .set_kv(
                "notify_settings",
                &serde_json::to_value(&legacy).unwrap(),
                1,
            )
            .unwrap();
        keyring.write(SMTP_PASSWORD, "fixture-newer-smtp").unwrap();

        let scrubbed = migrate_notify_settings(&storage, &keyring).unwrap();
        assert!(scrubbed.bark.device_key.is_empty());
        assert!(scrubbed.webhook.url.is_empty());
        assert!(scrubbed.wechat_push.token.is_empty());
        assert!(scrubbed.smtp.password.is_empty());
        assert_eq!(
            keyring.read(BARK_KEY).unwrap().unwrap().as_str(),
            legacy.bark.device_key
        );
        assert_eq!(
            keyring.read(WEBHOOK_URL).unwrap().unwrap().as_str(),
            legacy.webhook.url
        );
        assert_eq!(
            keyring.read(WECHAT_TOKEN).unwrap().unwrap().as_str(),
            legacy.wechat_push.token
        );
        assert_eq!(
            keyring.read(SMTP_PASSWORD).unwrap().unwrap().as_str(),
            "fixture-newer-smtp"
        );
        let json = storage
            .get_kv("notify_settings")
            .unwrap()
            .unwrap()
            .to_string();
        assert!(!json.contains("fixture-"));
        assert!(migrate_notify_settings(&storage, &keyring).is_ok());
    }

    #[test]
    fn empty_fields_preserve_existing_secrets_when_nonsecret_settings_change() {
        let storage = Storage::open(":memory:").unwrap();
        let keyring = MemoryKeyring::default();
        let mut settings = NotifySettings::default();
        settings.smtp.password = "fixture-smtp".into();
        let secrets = settings.take_secrets();
        save_notify_secrets(&keyring, &secrets, false).unwrap();
        storage.save_notify_settings(&settings).unwrap();

        settings.sound_enabled = false;
        let empty = settings.take_secrets();
        save_notify_secrets(&keyring, &empty, false).unwrap();
        storage.save_notify_settings(&settings).unwrap();
        assert_eq!(
            keyring.read(SMTP_PASSWORD).unwrap().unwrap().as_str(),
            "fixture-smtp"
        );
        assert!(!storage.get_notify_settings().unwrap().sound_enabled);
        assert!(
            storage
                .get_notify_settings()
                .unwrap()
                .smtp
                .password
                .is_empty()
        );
    }
}
