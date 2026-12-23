//! Association des téléphones : un code à usage unique, puis un jeton propre à chacun.

use crate::identity::base64_url;
use crate::state::AppState;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedPhone {
    pub name: String,
    /// Empreinte du jeton : lire le fichier de réglages ne permet pas de se connecter.
    pub token_sha256: String,
}

fn random_text(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    SystemRandom::new().fill(&mut buffer).expect("générateur aléatoire du système");
    base64_url(&buffer)
}

pub fn new_code() -> String {
    random_text(9)
}

fn hash(token: &str) -> String {
    base64_url(ring::digest::digest(&ring::digest::SHA256, token.as_bytes()).as_ref())
}

/// Échange le code affiché contre un jeton. Le code est aussitôt remplacé.
pub fn redeem(state: &AppState, code: &str, phone_id: &str, name: &str) -> Option<String> {
    {
        let mut current = state.pairing_code.lock().unwrap();
        // Les empreintes ont la même longueur et ne révèlent rien par leur temps de comparaison.
        if hash(&current) != hash(code) {
            return None;
        }
        *current = new_code();
    }
    let token = random_text(32);
    let phone = PairedPhone { name: name.to_string(), token_sha256: hash(&token) };
    state.settings.lock().unwrap().paired_phones.insert(phone_id.to_string(), phone);
    Some(token)
}

pub fn is_known(state: &AppState, phone_id: &str, token: &str) -> bool {
    let settings = state.settings.lock().unwrap();
    settings.paired_phones.get(phone_id).is_some_and(|p| p.token_sha256 == hash(token))
}

pub fn is_paired(state: &AppState, phone_id: &str) -> bool {
    state.settings.lock().unwrap().paired_phones.contains_key(phone_id)
}

/// Adresse du QR code. Le navigateur n'envoie pas la partie après `#`.
pub fn connection_url(state: &AppState) -> String {
    let address = web_address(state);
    let code = state.pairing_code.lock().unwrap().clone();
    let name: String = state
        .pc_name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    format!("{address}/#k={}&c={code}&n={name}", state.identity.fingerprint)
}

pub fn web_address(state: &AppState) -> String {
    format!("https://{}:{}", state.server_ip.lock().unwrap(), state.server_web_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_works_once_and_a_forgotten_phone_is_refused() {
        let state = AppState::default();
        let code = state.pairing_code.lock().unwrap().clone();
        assert!(redeem(&state, "faux", "tel", "Pixel").is_none());
        assert!(redeem(&state, "", "tel", "Pixel").is_none());

        let token = redeem(&state, &code, "tel", "Pixel").unwrap();
        assert!(redeem(&state, &code, "autre", "Intrus").is_none());
        assert!(is_known(&state, "tel", &token));
        assert!(!is_known(&state, "tel", "faux") && !is_known(&state, "autre", &token));
        assert!(!serde_json::to_string(&*state.settings.lock().unwrap()).unwrap().contains(&token));

        state.settings.lock().unwrap().paired_phones.remove("tel");
        assert!(!is_known(&state, "tel", &token));
    }

    #[test]
    fn the_qr_code_address_is_valid_whatever_the_pc_name() {
        let state = AppState { pc_name: "PC d'été".into(), ..AppState::default() };
        let url = connection_url(&state);
        assert!(url.starts_with("https://") && url.ends_with("&n=PC%20d%27%C3%A9t%C3%A9"), "{url}");
    }
}
