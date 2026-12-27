//! Email for password recovery.

use std::time::Duration;

use anyhow::Context;
use lettre::{
    message::{header::ContentType, Mailbox},
    transport::smtp::authentication::Credentials,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use url::Url;

use crate::config::{Config, SmtpTls};

pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    base_url: Url,
}

impl Mailer {
    pub fn from_config(config: &Config) -> anyhow::Result<Option<Self>> {
        let (Some(smtp), Some(base_url)) = (&config.smtp, &config.public_base_url) else {
            return Ok(None);
        };
        type Transport = AsyncSmtpTransport<Tokio1Executor>;
        let mut builder = match smtp.tls {
            SmtpTls::StartTls => Transport::starttls_relay(&smtp.host),
            SmtpTls::Tls => Transport::relay(&smtp.host),
            SmtpTls::None => Ok(Transport::builder_dangerous(&smtp.host)),
        }
        .context("AR3MIS_SMTP_HOST is not a valid host name")?
        .port(smtp.port)
        .timeout(Some(Duration::from_secs(15)));
        if let Some((username, password)) = &smtp.credentials {
            builder = builder.credentials(Credentials::new(username.clone(), password.clone()));
        }
        Ok(Some(Self {
            transport: builder.build(),
            from: smtp.from.clone(),
            base_url: base_url.clone(),
        }))
    }

    /// Whether the mail server currently answers and accepts our login.
    pub async fn is_available(&self) -> bool {
        match self.transport.test_connection().await {
            Ok(available) => available,
            Err(error) => {
                tracing::error!(%error, "the mail server cannot be used");
                false
            }
        }
    }

    pub async fn send_password_reset(
        &self,
        username: &str,
        email: &str,
        token: &str,
        valid_minutes: i64,
    ) -> anyhow::Result<()> {
        let link = reset_link(&self.base_url, token);
        let message = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(
                None,
                email
                    .parse()
                    .context("the address of the account is not valid")?,
            ))
            .subject("Reset your Ar3mis Cloud password")
            .header(ContentType::TEXT_PLAIN)
            .body(format!(
                "Hello {username},\n\
                 \n\
                 someone asked to reset the password of your Ar3mis Cloud account.\n\
                 To choose a new password, open this link within {valid_minutes} minutes:\n\
                 \n\
                 {link}\n\
                 \n\
                 The link works once. If you did not ask for this, ignore this email.\n\
                 Your password has not been changed.\n"
            ))?;
        self.transport
            .send(message)
            .await
            .context("the mail server did not accept the message")?;
        Ok(())
    }
}

/// The token is in the part of the address that browsers do not send to servers, so it
/// does not end up in access logs.
pub fn reset_link(base_url: &Url, token: &str) -> String {
    let mut link = base_url.clone();
    link.set_path("/reset-password");
    link.set_fragment(Some(&format!("token={token}")));
    link.into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn link() {
        let base = "https://cloud.example.com".parse().unwrap();
        assert_eq!(
            super::reset_link(&base, "abc-_1"),
            "https://cloud.example.com/reset-password#token=abc-_1"
        );
    }
}
