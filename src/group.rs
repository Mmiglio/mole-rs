use regex::Regex;

pub struct Grouping {
    pub spec: String,
    terms: Vec<(String, Option<Regex>)>,
}

impl Grouping {
    pub fn parse(spec: &str) -> Result<Option<Grouping>, String> {
        let mut terms = Vec::new();
        for term in spec.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            match term.split_once("=~") {
                Some((key, pattern)) => {
                    let re = Regex::new(pattern.trim()).map_err(|e| why(&e.to_string()))?;
                    terms.push((key.trim().to_string(), Some(re)));
                }
                None => terms.push((term.to_string(), None)),
            }
        }
        Ok((!terms.is_empty()).then(|| Grouping {
            spec: spec.to_string(),
            terms,
        }))
    }

    pub fn value(&self, labels: &[(String, String)]) -> Option<String> {
        let mut parts = Vec::with_capacity(self.terms.len());
        for (key, re) in &self.terms {
            let value = labels
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())?;
            match re {
                None => parts.push(value.to_string()),
                Some(re) => {
                    let caught = re.captures(value)?;
                    // the capture if the pattern has one, else what it matched
                    let part = caught.get(1).or_else(|| caught.get(0))?;
                    parts.push(part.as_str().to_string());
                }
            }
        }
        Some(parts.join(" | "))
    }
}

// the regex crate lays its error out over four lines, the last one says what is wrong
fn why(e: &str) -> String {
    e.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(e)
        .trim()
        .into()
}

#[cfg(test)]
mod tests {
    use super::Grouping;

    fn labels(name: &str) -> Vec<(String, String)> {
        vec![
            ("instance".into(), "127.0.0.1:9464".into()),
            ("name".into(), name.into()),
        ]
    }

    #[test]
    fn terms() {
        let g = Grouping::parse("instance, name=~(puppi-core\\d)")
            .unwrap()
            .unwrap();
        assert_eq!(
            g.value(&labels("puppi-core1-3")).as_deref(),
            Some("127.0.0.1:9464 | puppi-core1")
        );
        // a term that matches nothing drops the series
        assert_eq!(g.value(&labels("scouting-0")), None);

        let whole = Grouping::parse("name").unwrap().unwrap();
        assert_eq!(whole.value(&labels("a-b")).as_deref(), Some("a-b"));
        assert!(Grouping::parse("  ").unwrap().is_none());
        assert_eq!(
            Grouping::parse("name=~(").err().as_deref(),
            Some("error: unclosed group")
        );
    }
}
