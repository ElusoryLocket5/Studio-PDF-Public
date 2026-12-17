//! Verifica puntuale, al momento del controllo, dei certificati pubblici.
//! Il PKCS#12 e i dati del PDF non vengono mai passati al comando security.
#[cfg(target_os = "macos")]
use super::PrivateDirectory;
use super::{openssl, successful, Result};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificatePeriod {
    Current,
    Expired,
    Future,
}

impl CertificatePeriod {
    fn description(self) -> &'static str {
        match self {
            Self::Current => crate::localization::tr("nel periodo di validità"),
            Self::Expired => crate::localization::tr("scaduto"),
            Self::Future => crate::localization::tr("non ancora valido"),
        }
    }

    pub(super) fn check_before_signing(self) -> Result<()> {
        if self != Self::Current {
            return Err(crate::localized!("Certificato {}. Controlla la data del Mac o scegli un’altra identità." => "Certificate {}. Check the date on your Mac or choose another identity.",
                self.description()
            )
            .into());
        }
        Ok(())
    }
}

pub(super) struct Certificate {
    pub period: CertificatePeriod,
    pub trusted: Option<bool>,
    pub fingerprint: String,
    pub description: String,
}

// x509 -dates usa il formato ASN1_TIME_print, sempre UTC. Si evita la dipendenza
// da impostazioni locali, fuso orario e formati data configurati dall'utente.
fn utc_seconds(value: &str) -> Option<i64> {
    let parts: Vec<_> = value.split_ascii_whitespace().collect();
    let [month, day, time, year, "GMT"] = parts.as_slice() else {
        return None;
    };
    let year = year
        .parse::<i64>()
        .ok()
        .filter(|y| (1..=9999).contains(y))?;
    let day = day.parse::<i64>().ok()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| m == month)?;
    let fields = time
        .split(':')
        .map(str::parse::<i64>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    let [h @ 0..=23, m @ 0..=59, s @ 0..=59] = fields.as_slice() else {
        return None;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let lengths = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=lengths[month]).contains(&day) {
        return None;
    }
    let before = |y: i64| (y - 1) * 365 + (y - 1) / 4 - (y - 1) / 100 + (y - 1) / 400;
    let days = before(year) - before(1970) + lengths[..month].iter().sum::<i64>() + day - 1;
    Some(days * 86400 + h * 3600 + m * 60 + s)
}

fn pem_certificates(path: &Path) -> Result<Vec<String>> {
    // Solo blocchi PEM pubblici emessi da OpenSSL. Escludi gli attributi delle bag PKCS#12.
    let bytes = fs::read(path)?;
    if bytes.len() > 1024 * 1024 {
        return Err("Catena dei certificati troppo grande.".into());
    }
    let mut result = Vec::new();
    let mut pem = String::new();
    for line in String::from_utf8_lossy(&bytes).lines() {
        if line == "-----BEGIN CERTIFICATE-----" {
            if !pem.is_empty() || result.len() >= 32 {
                return Err("Catena dei certificati ambigua o troppo lunga.".into());
            }
        } else if pem.is_empty() {
            continue;
        }
        pem.push_str(line);
        pem.push('\n');
        if line == "-----END CERTIFICATE-----" {
            result.push(std::mem::take(&mut pem));
        }
    }
    if !pem.is_empty() {
        return Err("Certificato incompleto.".into());
    }
    Ok(result)
}

#[cfg(target_os = "macos")]
fn local_trust(leaf: &str, chain: &Path) -> Option<bool> {
    // L'utilità di sistema interroga Security.framework. -N esclude la lista di
    // ricerca dei portachiavi, -L vieta il download delle CA, -R offline limita
    // la revoca alla cache. Nessun certificato allegato viene passato come radice.
    let dir = PrivateDirectory::new().ok()?;
    let mut cmd = std::process::Command::new("/usr/bin/security");
    cmd.args([
        "verify-cert",
        "-p",
        "basic",
        "-N",
        "-L",
        "-R",
        "offline",
        "-v",
    ]);
    let mut certs = vec![leaf.to_owned()];
    for other in pem_certificates(chain).ok()? {
        if !certs.contains(&other) {
            certs.push(other);
        }
    }
    for (i, pem) in certs.iter().enumerate() {
        let path = dir.file(&format!("cert-{i}.pem"), pem.as_bytes()).ok()?;
        cmd.arg("-c").arg(path);
    }
    let result = cmd.stdin(std::process::Stdio::null()).output().ok()?;
    trust_result(
        result.status.success(),
        &[result.stdout, result.stderr].concat(),
    )
}

#[cfg(any(test, target_os = "macos"))]
fn trust_result(success: bool, output: &[u8]) -> Option<bool> {
    // Conferma solo con esito positivo del comando e un unico risultato
    // SecTrustResultType Proceed (1) o Unspecified (4). In assenza di trustd
    // il codice 0 indica che la catena non è stata valutata.
    let output = std::str::from_utf8(output).ok()?;
    let mut values = output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("TrustResultValue"));
    let value = values.next()?.trim_start().strip_prefix('=')?.trim();
    if values.next().is_some() {
        return None;
    }
    match value.strip_suffix(';').unwrap_or(value).trim() {
        "1" | "4" if success => Some(true),
        "3" | "5" | "6" => Some(false),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
fn local_trust(_: &str, _: &Path) -> Option<bool> {
    None
}

pub(super) fn inspect(signer: &Path, chain: &Path) -> Result<Certificate> {
    let leaf = pem_certificates(signer)?;
    let [leaf] = leaf.as_slice() else {
        return Err("Serve un solo certificato del firmatario.".into());
    };
    let mut cmd = openssl();
    cmd.args(["x509", "-in"]).arg(signer).args([
        "-noout",
        "-nameopt",
        "RFC2253",
        "-subject",
        "-issuer",
        "-serial",
        "-dates",
        "-sha256",
        "-fingerprint",
    ]);
    let output = successful(
        cmd.output()?,
        crate::localization::tr("Certificato del firmatario non leggibile"),
    )?;
    let raw = String::from_utf8_lossy(&output.stdout);
    let field = |key: &str| -> Result<&str> {
        let mut values = raw.lines().filter_map(|line| {
            let (label, value) = line.split_once('=')?;
            label
                .trim()
                .eq_ignore_ascii_case(key)
                .then_some(value.trim())
        });
        let value = values.next().ok_or("Dato mancante nel certificato.")?;
        if values.next().is_some()
            || value.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err("Dato ambiguo nel certificato.".into());
        }
        Ok(value)
    };
    let from = field("notBefore")?;
    let until = field("notAfter")?;
    let start = utc_seconds(from).ok_or("Inizio validità del certificato non leggibile.")?;
    let end = utc_seconds(until).ok_or("Scadenza del certificato non leggibile.")?;
    if end < start {
        return Err("Intervallo di validità del certificato incoerente.".into());
    }
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
    let period = if now < start {
        CertificatePeriod::Future
    } else if now > end {
        CertificatePeriod::Expired
    } else {
        CertificatePeriod::Current
    };
    let fingerprint = field("SHA256 Fingerprint")?;
    if fingerprint.len() != 95
        || !fingerprint
            .split(':')
            .all(|byte| byte.len() == 2 && byte.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err("Impronta del certificato non leggibile.".into());
    }
    let trusted = local_trust(leaf, chain);
    let chain_status = match trusted {
        Some(true) => crate::localization::tr("confermata"),
        Some(false) => crate::localization::tr("non confermata"),
        None => crate::localization::tr("verifica non disponibile"),
    };
    let description = crate::localized!("Intestatario · {}\nEmittente · {}\nNumero di serie · {}\nValido dal · {from}\nValido fino al · {until}\nAlla verifica · {}\nCatena X.509 locale macOS · {chain_status}\nImpronta SHA-256 · {fingerprint}" => "Subject · {}\nIssuer · {}\nSerial number · {}\nValid from · {from}\nValid until · {until}\nAt verification · {}\nLocal macOS X.509 chain · {chain_status}\nSHA-256 fingerprint · {fingerprint}",
        field("subject")?, field("issuer")?, field("serial")?, period.description()
    );
    Ok(Certificate {
        period,
        trusted,
        fingerprint: fingerprint.to_string(),
        description,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catena_distinta_da_servizio_indisponibile() {
        assert_eq!(trust_result(true, b"TrustResultValue = 4;"), Some(true));
        assert_eq!(
            trust_result(false, b"    TrustResultValue = 5;\n"),
            Some(false)
        );
        assert_eq!(trust_result(false, b"TrustResultValue = 0;"), None);
        assert_eq!(trust_result(false, b"TrustResultValue = 4;"), None);
        assert_eq!(trust_result(false, b""), None);
        assert_eq!(trust_result(true, b"TrustResultValue=1;"), Some(true));
        for code in [3, 5, 6] {
            assert_eq!(
                trust_result(true, format!("TrustResultValue = {code};").as_bytes()),
                Some(false)
            );
        }
        for value in [
            "",
            "TrustResultValue = 0;",
            "TrustResultValue = 7;",
            "TrustResultValue = 4;\nTrustResultValue = 0;",
            "TrustResultValue = ?;",
        ] {
            assert_eq!(trust_result(true, value.as_bytes()), None);
        }
    }
    #[test]
    fn date_utc_senza_fuso_locale() {
        assert_eq!(utc_seconds("Jan  1 00:00:00 1970 GMT"), Some(0));
        assert_eq!(utc_seconds("Feb 29 00:00:00 2000 GMT"), Some(951782400));
        assert_eq!(utc_seconds("Mar  1 00:00:00 2000 GMT"), Some(951868800));
        assert_eq!(utc_seconds("Feb 29 00:00:00 2100 GMT"), None);
        assert_eq!(utc_seconds("Dec 17 24:00:00 2026 GMT"), None);
        assert_eq!(utc_seconds("Dec 17 01:00:00 2026 CET"), None);
    }
}
