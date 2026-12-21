use super::state::{WizardState, resolve_secret};
pub type Check = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
pub fn whole_number(min: i64) -> Check {
    Box::new(move |v| {
        let v = v.trim();
        if v.is_empty() || v == "0" || v.parse::<i64>().is_ok_and(|n| n >= min) {
            Ok(())
        } else {
            Err(format!("a whole number ≥ {min}, or empty for the default"))
        }
    })
}
pub fn positive_float(v: &str) -> Result<(), String> {
    let v = v.trim();
    if v.is_empty() || v.parse::<f64>().is_ok_and(|f| f > 0.0 && f.is_finite()) {
        Ok(())
    } else {
        Err("a price in $/h, e.g. 1.20".into())
    }
}
pub fn https_url(v: &str) -> Result<(), String> {
    let v = v.trim();
    if v.is_empty() {
        return Err("required".into());
    }
    if url::Url::parse(v)
        .is_ok_and(|u| ["http", "https"].contains(&u.scheme()) && u.host_str().is_some())
    {
        Ok(())
    } else {
        Err("a URL like https://pub-….r2.dev".into())
    }
}
pub fn provider_options() -> Vec<(&'static str, &'static str)> {
    vec![
        ("RunPod", "runpod"),
        ("Vast.ai (cheapest verified host)", "vast"),
        ("Lium.io (cheapest reliable host)", "lium"),
    ]
}
impl WizardState {
    pub fn configured_provider_options(&self) -> Vec<(&'static str, &'static str)> {
        provider_options()
            .into_iter()
            .filter(|(_, id)| match *id {
                "runpod" => !self.runpod_key().is_empty(),
                "vast" => !self.vast_key().is_empty(),
                "lium" => !self.lium_key().is_empty(),
                _ => false,
            })
            .collect()
    }
    pub fn provider_keys(&self, typed: &str) -> Result<(), String> {
        if self.runpod_key().is_empty()
            && self.vast_key().is_empty()
            && resolve_secret(self.current("LIUM_API_KEY"), typed).is_empty()
        {
            Err("set at least one provider key".into())
        } else {
            Ok(())
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validators() {
        assert!(whole_number(512)("100").is_err());
        for s in ["", "0", "8192"] {
            assert!(whole_number(512)(s).is_ok());
        }
        assert!(whole_number(1)("abc").is_err());
        assert!(positive_float("0").is_err());
        assert!(positive_float("1.2").is_ok());
        assert!(positive_float("NaN").is_err());
        assert!(https_url("pub.r2.dev").is_err());
        assert!(https_url("https://pub.r2.dev").is_ok());
    }
    #[test]
    fn cloud_keys_and_provider_options() {
        let s = WizardState::new(Default::default());
        assert!(s.provider_keys("").is_err());
        assert!(s.provider_keys("key").is_ok());
        assert_eq!(
            provider_options()
                .iter()
                .map(|(_, id)| *id)
                .collect::<Vec<_>>(),
            ["runpod", "vast", "lium"]
        );
        let mut two = WizardState::new(Default::default());
        two.runpod = "rp".into();
        two.lium = "lm".into();
        assert_eq!(
            two.configured_provider_options()
                .iter()
                .map(|(_, id)| *id)
                .collect::<Vec<_>>(),
            ["runpod", "lium"]
        );
    }
}
