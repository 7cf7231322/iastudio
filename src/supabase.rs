use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{env, path::Path, time::Duration};

#[derive(Clone, Debug)]
pub struct Config {
    pub url: String,
    pub anon_key: String,
}

impl Config {
    pub fn from_environment() -> Result<Self, String> {
        let config_path = env::var_os("STUDIO_IA_SUPABASE_ENV")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                env::var_os("LOCALAPPDATA")
                    .map(std::path::PathBuf::from)
                    .map(|dir| dir.join("Studio IA").join("supabase.env"))
                    .filter(|path| path.exists())
            })
            .or_else(|| {
                Path::new(".env")
                    .exists()
                    .then(|| Path::new(".env").to_path_buf())
            });
        if let Some(path) = config_path {
            dotenvy::from_path(&path).map_err(|error| {
                format!("Impossible de charger la configuration de connexion : {error}")
            })?;
        }
        let url = env::var("SUPABASE_URL")
            .ok()
            .filter(|value| value.starts_with("https://"))
            .map(|value| value.trim_end_matches('/').to_owned())
            .ok_or_else(|| {
                "L’adresse du service de connexion doit être une URL HTTPS.".to_owned()
            })?;
        let anon_key = env::var("SUPABASE_ANON_KEY")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                "La clé publique du service de connexion n’est pas configurée.".to_owned()
            })?;
        Self::new(url, anon_key)
    }

    fn new(url: String, anon_key: String) -> Result<Self, String> {
        if !(anon_key.starts_with("sb_publishable_") || anon_key.starts_with("eyJ")) {
            return Err("Utilise une clé publique valide pour le service de connexion.".into());
        }
        if !url.starts_with("https://") {
            return Err("L’adresse du service de connexion doit utiliser HTTPS.".into());
        }
        let url = url.trim_end_matches('/').to_owned();
        Ok(Self { url, anon_key })
    }

    pub fn status(&self) -> String {
        "Service de connexion configuré.".into()
    }

    pub fn auth_sign_in(&self, email: &str, password: &str) -> Result<Value, String> {
        self.post(
            "/auth/v1/token?grant_type=password",
            &serde_json::json!({"email": email, "password": password}),
            None,
        )
    }

    pub fn auth_sign_up(&self, email: &str, password: &str) -> Result<Value, String> {
        self.post(
            "/auth/v1/signup",
            &serde_json::json!({"email": email, "password": password}),
            None,
        )
    }

    pub fn upsert_conversation(
        &self,
        access_token: &str,
        user_id: &str,
        id: &str,
        title: &str,
        messages: &Value,
    ) -> Result<(), String> {
        self.post(
            "/rest/v1/conversations?on_conflict=user_id,id",
            &json!({
                "id": id,
                "user_id": user_id,
                "title": title,
                "messages": messages,
            }),
            Some(access_token),
        )
        .map(|_| ())
    }

    pub fn upload_attachment(
        &self,
        access_token: &str,
        object_name: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        if !valid_object_name(object_name) {
            return Err("Nom de pièce jointe invalide.".into());
        }
        let url = format!(
            "{}/storage/v1/object/studio-attachments/{}",
            self.url, object_name
        );
        let response = self
            .client()?
            .post(url)
            .header("apikey", &self.anon_key)
            .bearer_auth(access_token)
            .header("Content-Type", "image/png")
            .body(bytes.to_vec())
            .send()
            .map_err(|error| format!("Échec du téléversement : {error}"))?;
        Self::parse_response(response).map(|_| ())
    }

    fn post(&self, path: &str, body: &Value, access_token: Option<&str>) -> Result<Value, String> {
        let mut request = self
            .client()?
            .post(format!("{}{}", self.url, path))
            .header("apikey", &self.anon_key)
            .header("Prefer", "resolution=merge-duplicates,return=minimal")
            .json(body);
        if let Some(access_token) = access_token {
            request = request.bearer_auth(access_token);
        }
        let response = request
            .send()
            .map_err(|error| format!("Requête de connexion impossible : {error}"))?;
        Self::parse_response(response)
    }

    fn client(&self) -> Result<Client, String> {
        Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| format!("Client HTTPS indisponible : {error}"))
    }

    fn parse_response(response: reqwest::blocking::Response) -> Result<Value, String> {
        let status = response.status();
        let body = response
            .text()
            .map_err(|error| format!("Réponse du service illisible : {error}"))?;
        if !status.is_success() {
            return Err(format!("Le service a répondu {status} : {body}"));
        }
        if body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&body)
            .map_err(|error| format!("Réponse du service invalide : {error}"))
    }
}

fn valid_object_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_server_secret_as_anon_key() {
        for key in ["sb_secret_private", "sbp_personal", "service_role_private"] {
            assert!(Config::new("https://example.invalid".into(), key.into()).is_err());
        }
    }

    #[test]
    fn loads_public_client_configuration() {
        let config = Config::new(
            "https://example.invalid/".into(),
            "sb_publishable_test".into(),
        )
        .unwrap();
        assert_eq!(config.url, "https://example.invalid");
        assert_eq!(config.anon_key, "sb_publishable_test");
        assert!(!config.status().to_lowercase().contains("supabase"));
    }

    #[test]
    fn attachment_object_names_are_confined_to_safe_path_segments() {
        assert!(valid_object_name("user-id/Pasted-Image-123.png"));
        assert!(!valid_object_name("../other-user/image.png"));
        assert!(!valid_object_name("user-id/with spaces.png"));
        assert!(!valid_object_name("user-id//image.png"));
    }
}
