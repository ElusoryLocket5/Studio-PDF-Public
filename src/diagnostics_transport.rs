//! Solo dopo revisione. Destinatario e informativa non provengono da preferenze,
//! variabili di ambiente, documenti o feed degli aggiornamenti.
use super::{Consent, RELEASE};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};

struct Review {
    release: &'static str,
    host: &'static str,
    controller: &'static str,
}

// Questa distribuzione non ha una destinazione e non può effettuare invii.
// Un'eventuale attivazione richiede revisione e compilazione di una nuova build.
const APPROVED: Option<Review> = None;

impl Review {
    fn valid(&self) -> bool {
        self.release == RELEASE
            && !self.controller.trim().is_empty()
            && self.host.len() <= 253
            && self.host.contains('.')
            && self.host.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            })
            && self
                .host
                .rsplit('.')
                .next()
                .is_some_and(|s| s.bytes().all(|c| c.is_ascii_lowercase()))
    }

    fn command(&self) -> Command {
        // Un processo per rapporto, senza stato condiviso. --disable deve essere il
        // primo argomento perché curl non legga configurazioni dell'utente.
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.env_clear()
            .args([
                "--disable",
                "--silent",
                "--proto",
                "=https",
                "--tlsv1.2",
                "--connect-timeout",
                "3",
                "--max-time",
                "5",
                "--retry",
                "0",
                "--max-redirs",
                "0",
                "--proxy",
                "",
                "--no-netrc",
                "--request",
                "POST",
                "--header",
                "Content-Type: application/json; charset=utf-8",
                "--header",
                "Cache-Control: no-store",
                "--header",
                "User-Agent:",
                "--header",
                "Cookie:",
                "--header",
                "Authorization:",
                "--header",
                "Referer:",
                "--max-filesize",
                "512",
                "--output",
                "/dev/null",
                "--write-out",
                "%{http_code}",
                "--data-binary",
                "@-",
                "--url",
            ])
            .arg(format!("https://{}/v1/rapporti", self.host))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd
    }
}

fn approved() -> Option<Review> {
    APPROVED.filter(|review| review.valid() && cfg!(all(target_os = "macos", not(test))))
}

pub(super) fn disclosure() -> Option<String> {
    let target = approved()?;
    Some(
        studio_pdf::localized!("{} riceverà questi quattro valori per correggere gli errori più frequenti. Conservazione dei conteggi giornalieri per 30 giorni. Il fornitore gestisce i dati di connessione, incluso l’indirizzo IP. Informativa e tempi delle copie di ripristino su https://{}/privacy" => "{} will receive these four values to help fix recurring errors. Daily counts are kept for 30 days. The provider handles connection data, including your IP address. See https://{}/privacy for the privacy policy and backup retention period.",
            target.controller, target.host
        ),
    )
}

pub(super) fn dispatch(consent: Consent) -> Option<Receiver<bool>> {
    let target = approved()?;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("rapporto-approvato".into())
        .spawn(move || {
            let once = || -> std::io::Result<bool> {
                let mut child = target.command().spawn()?;
                let wrote = child
                    .stdin
                    .take()
                    .is_some_and(|mut pipe| pipe.write_all(consent.0.as_bytes()).is_ok());
                let response = child.wait_with_output()?;
                Ok(wrote && response.status.success() && response.stdout == b"204")
            };
            let _ = tx.send(once().unwrap_or(false));
        })
        .ok()?;
    Some(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn richiesta_solo_sintetica_senza_processo() {
        let mut review = Review {
            release: RELEASE,
            host: "prova.invalid",
            controller: "Esempio",
        };
        assert!(review.valid());
        let cmd = review.command();
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        assert_eq!(args[0], "--disable");
        assert_eq!(args.last(), Some(&"https://prova.invalid/v1/rapporti"));
        for pair in [
            ["--max-time", "5"],
            ["--retry", "0"],
            ["--max-redirs", "0"],
            ["--proto", "=https"],
            ["--data-binary", "@-"],
        ] {
            assert!(args.windows(2).any(|p| p == pair));
        }
        assert!(!args
            .iter()
            .any(|s| ["--location", "--insecure", "--user", "--cookie"].contains(s)));
        for host in [
            "",
            "http://prova.invalid",
            "prova.invalid:80",
            "prova.invalid.",
            "prova.invalid/x",
            "a@prova.invalid",
            "prova.invalid?x",
            "127.0.0.1",
        ] {
            review.host = host;
            assert!(!review.valid());
        }
        assert!(APPROVED.is_none() && approved().is_none() && disclosure().is_none());
    }
}
