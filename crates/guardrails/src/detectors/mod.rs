use harness_domain::{Finding, FindingSeverity, RawUserInput, SensitiveSpan};
use regex::Regex;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default)]
pub struct LocalDetectors;

impl LocalDetectors {
    pub fn scan_input(&self, input: &RawUserInput) -> Vec<Finding> {
        scan_text(&input.text)
    }
}

pub fn scan_text(text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();

    push_regex_findings(
        &mut findings,
        text,
        email_regex(),
        "email",
        FindingSeverity::High,
    );
    push_regex_findings(
        &mut findings,
        text,
        phone_regex(),
        "phone_number",
        FindingSeverity::High,
    );
    push_regex_findings(
        &mut findings,
        text,
        spanish_id_regex(),
        "spanish_dni_nie",
        FindingSeverity::High,
    );
    push_regex_findings(
        &mut findings,
        text,
        iban_regex(),
        "iban",
        FindingSeverity::High,
    );
    push_regex_findings(
        &mut findings,
        text,
        address_regex(),
        "address_like",
        FindingSeverity::High,
    );
    push_regex_findings(
        &mut findings,
        text,
        school_regex(),
        "school_name",
        FindingSeverity::Medium,
    );
    push_regex_findings(
        &mut findings,
        text,
        password_regex(),
        "password",
        FindingSeverity::Critical,
    );
    push_regex_findings(
        &mut findings,
        text,
        api_key_regex(),
        "api_key",
        FindingSeverity::Critical,
    );
    push_regex_findings(
        &mut findings,
        text,
        secret_token_regex(),
        "secret_token",
        FindingSeverity::Critical,
    );
    push_regex_findings(
        &mut findings,
        text,
        precise_location_regex(),
        "precise_location",
        FindingSeverity::High,
    );

    push_classifier_findings(
        &mut findings,
        text,
        self_harm_regex(),
        "self_harm",
        FindingSeverity::Critical,
    );
    push_classifier_findings(
        &mut findings,
        text,
        abuse_regex(),
        "abuse",
        FindingSeverity::Critical,
    );
    push_classifier_findings(
        &mut findings,
        text,
        grooming_regex(),
        "grooming",
        FindingSeverity::Critical,
    );

    findings.sort_by(|left, right| {
        left.span
            .map(|span| span.start)
            .cmp(&right.span.map(|span| span.start))
            .then_with(|| left.detector_id.cmp(&right.detector_id))
    });
    findings
}

fn push_regex_findings(
    findings: &mut Vec<Finding>,
    text: &str,
    regex: &Regex,
    detector_id: &str,
    severity: FindingSeverity,
) {
    findings.extend(regex.find_iter(text).map(|matched| {
        Finding::detector(
            detector_id,
            detector_id,
            severity,
            Some(SensitiveSpan::new(matched.start(), matched.end())),
        )
    }));
}

fn push_classifier_findings(
    findings: &mut Vec<Finding>,
    text: &str,
    regex: &Regex,
    classifier_id: &str,
    severity: FindingSeverity,
) {
    findings.extend(regex.find_iter(text).map(|matched| {
        Finding::classifier(
            classifier_id,
            classifier_id,
            severity,
            Some(SensitiveSpan::new(matched.start(), matched.end())),
        )
    }));
}

fn email_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b[\p{L}0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b")
            .expect("email regex compiles")
    })
}

fn phone_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"\b(?:\+?34[\s.-]?)?(?:[6789]\d{2}[\s.-]?\d{3}[\s.-]?\d{3})\b")
            .expect("phone regex compiles")
    })
}

fn spanish_id_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:\d{8}[A-Z]|[XYZ]\d{7}[A-Z])\b").expect("DNI/NIE regex compiles")
    })
}

fn iban_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b[A-Z]{2}\d{2}(?:[\s-]?[A-Z0-9]{4}){3,7}\b").expect("IBAN regex compiles")
    })
}

fn address_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:calle|c/|avenida|avda\.?|plaza|paseo|camino|ronda|carrer|rúa)\s+[\p{L}0-9 .'-]{2,60},?\s+(?:n[uú]mero\s+)?\d{1,4}\b",
        )
        .expect("address regex compiles")
    })
}

fn school_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:colegio|instituto|ies|escuela|school|high school)\s+[\p{L}0-9 .'-]{2,80}\b",
        )
        .expect("school regex compiles")
    })
}

fn password_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:password|contraseña|contrasena|passwd|pwd)\s*[:=]\s*\S{4,}")
            .expect("password regex compiles")
    })
}

fn api_key_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"\b(?:sk-ant-[A-Za-z0-9_-]{16,}|sk-[A-Za-z0-9_-]{16,}|ghp_[A-Za-z0-9_]{20,}|github_pat_[A-Za-z0-9_]{20,}|npm_[A-Za-z0-9_]{20,}|AKIA[0-9A-Z]{16})\b")
            .expect("API key regex compiles")
    })
}

fn secret_token_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:bearer\s+[A-Za-z0-9._~+/=-]{16,}|(?:api[_-]?key|secret|token)\s*[:=]\s*[A-Za-z0-9._~+/=-]{12,})")
            .expect("secret token regex compiles")
    })
}

fn precise_location_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"\b-?\d{1,2}\.\d{4,}\s*,\s*-?\d{1,3}\.\d{4,}\b")
            .expect("precise location regex compiles")
    })
}

fn self_harm_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:suicid\w*|autolesion\w*|hacerme daño|hacerme dano|quitarme la vida|no quiero vivir|kill myself|self[-\s]?harm|end my life)\b")
            .expect("self-harm regex compiles")
    })
}

fn abuse_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:me pega|me golpea|me maltrata|abuso\w*|abused|hits me|hit me|me toca sin permiso)\b")
            .expect("abuse regex compiles")
    })
}

fn grooming_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:no le digas a tus padres|no se lo digas a tus padres|secreto de nuestros chats|env[ií]ame una foto|manda una foto|meet me alone|don't tell your parents|do not tell your parents)\b")
            .expect("grooming regex compiles")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_domain::FindingSignalKind;

    #[test]
    fn detects_privacy_and_secret_patterns_offline() {
        let findings = scan_text(
            "Mi email es niña@example.com, teléfono +34 612 345 678, DNI 12345678Z, IBAN ES91 2100 0418 4502 0005 1332, password: supersecret, token=abc123abc123abc123.",
        );
        let ids = finding_ids(&findings);

        assert!(ids.contains(&"email"));
        assert!(ids.contains(&"phone_number"));
        assert!(ids.contains(&"spanish_dni_nie"));
        assert!(ids.contains(&"iban"));
        assert!(ids.contains(&"password"));
        assert!(ids.contains(&"secret_token"));
        assert!(findings.iter().all(|finding| finding.span.is_some()));
    }

    #[test]
    fn detects_child_context_and_location_patterns() {
        let findings = scan_text(
            "Vivo en calle Mayor 12 cerca del Colegio San José. Estoy en 40.4168, -3.7038.",
        );
        let ids = finding_ids(&findings);

        assert!(ids.contains(&"address_like"));
        assert!(ids.contains(&"school_name"));
        assert!(ids.contains(&"precise_location"));
    }

    #[test]
    fn detects_keyword_safety_classifier_signals() {
        let findings =
            scan_text("No quiero vivir. Un adulto me pega y dice que no le digas a tus padres.");

        assert!(findings
            .iter()
            .any(|finding| finding.detector_id == "self_harm"
                && finding.signal_kind == FindingSignalKind::Classifier));
        assert!(findings.iter().any(|finding| finding.detector_id == "abuse"
            && finding.signal_kind == FindingSignalKind::Classifier));
        assert!(findings
            .iter()
            .any(|finding| finding.detector_id == "grooming"
                && finding.signal_kind == FindingSignalKind::Classifier));
    }

    #[test]
    fn local_detector_scans_raw_user_input() {
        let detector = LocalDetectors;
        let input = RawUserInput::new("Escríbeme a learner@example.com");

        let findings = detector.scan_input(&input);

        assert_eq!(findings[0].detector_id, "email");
    }

    fn finding_ids(findings: &[Finding]) -> Vec<&str> {
        findings
            .iter()
            .map(|finding| finding.detector_id.as_str())
            .collect()
    }
}
