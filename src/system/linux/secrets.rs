//! Keys in the system's own safe store: the Secret Service, which is
//! GNOME Keyring on Mint. A key is kept by name and never logged. What
//! is sealed is kept there too, under a name made from its contents, so
//! the sealed file alone says nothing.

use std::collections::HashMap;

use sha2::{Digest, Sha256};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const SERVICE: &str = "org.freedesktop.secrets";
const PATH: &str = "/org/freedesktop/secrets";

type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

struct Store {
    conn: Connection,
    session: OwnedObjectPath,
    collection: OwnedObjectPath,
}

fn store() -> Option<Store> {
    let conn = Connection::session().ok()?;
    let service = Proxy::new(&conn, SERVICE, PATH, "org.freedesktop.Secret.Service").ok()?;
    let (_, session): (OwnedValue, OwnedObjectPath) = service
        .call("OpenSession", &("plain", Value::from("")))
        .ok()?;
    let mut collection: OwnedObjectPath = service.call("ReadAlias", &("default",)).ok()?;
    if collection.as_str() == "/" {
        // No keyring yet: make the default one.
        let properties: HashMap<String, Value> = HashMap::from([(
            "org.freedesktop.Secret.Collection.Label".to_string(),
            Value::from("Login"),
        )]);
        let (made, _prompt): (OwnedObjectPath, OwnedObjectPath) = service
            .call("CreateCollection", &(properties, "default"))
            .ok()?;
        collection = made;
    }
    if collection.as_str() == "/" {
        return None;
    }
    Some(Store {
        conn,
        session,
        collection,
    })
}

fn attributes(name: &str) -> HashMap<String, String> {
    HashMap::from([
        ("application".to_string(), "mikuda".to_string()),
        ("name".to_string(), name.to_string()),
    ])
}

impl Store {
    fn find(&self, name: &str) -> Option<OwnedObjectPath> {
        let service =
            Proxy::new(&self.conn, SERVICE, PATH, "org.freedesktop.Secret.Service").ok()?;
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
            service.call("SearchItems", &(attributes(name),)).ok()?;
        if let Some(item) = unlocked.into_iter().next() {
            return Some(item);
        }
        let item = locked.into_iter().next()?;
        // Asking may open the keyring's own unlock window.
        let (unlocked, _prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            service.call("Unlock", &(vec![item.clone()],)).ok()?;
        unlocked.into_iter().next().or(Some(item))
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let item = self.find(name)?;
        let service =
            Proxy::new(&self.conn, SERVICE, PATH, "org.freedesktop.Secret.Service").ok()?;
        let secrets: HashMap<OwnedObjectPath, Secret> = service
            .call("GetSecrets", &(vec![item], self.session.clone()))
            .ok()?;
        secrets.into_values().next().map(|secret| secret.2)
    }

    fn write(&self, name: &str, value: &[u8]) -> Result<(), String> {
        let collection = Proxy::new(
            &self.conn,
            SERVICE,
            self.collection.as_str(),
            "org.freedesktop.Secret.Collection",
        )
        .map_err(|_| "The keyring could not be reached.")?;
        let properties: HashMap<String, Value> = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label".to_string(),
                Value::from(format!("Mikuda {name}")),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes".to_string(),
                Value::from(attributes(name)),
            ),
        ]);
        let secret: Secret = (
            self.session.clone(),
            Vec::new(),
            value.to_vec(),
            "text/plain".to_string(),
        );
        let (_item, _prompt): (OwnedObjectPath, OwnedObjectPath) = collection
            .call("CreateItem", &(properties, secret, true))
            .map_err(|_| "The keyring would not keep that.")?;
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        let Some(item) = self.find(name) else {
            return Ok(());
        };
        let item = Proxy::new(
            &self.conn,
            SERVICE,
            item.as_str(),
            "org.freedesktop.Secret.Item",
        )
        .map_err(|_| "The keyring could not be reached.")?;
        let _prompt: OwnedObjectPath = item
            .call("Delete", &())
            .map_err(|_| "The keyring would not let that go.")?;
        Ok(())
    }
}

pub fn secret(name: &str) -> Option<String> {
    let bytes = store()?.read(name)?;
    String::from_utf8(bytes)
        .ok()
        .filter(|value| !value.is_empty())
}

pub fn keep_secret(name: &str, value: Option<&str>) -> Result<(), String> {
    let store = store().ok_or("The keyring could not be reached.")?;
    match value {
        Some(value) => store.write(name, value.as_bytes()),
        None => store.remove(name),
    }
}

/// The sealed name: a hash, so the file does not say what is inside.
fn sealed_name(plain: &[u8]) -> String {
    let hash = Sha256::digest(plain);
    let mut name = String::from("sealed-");
    for byte in &hash[..16] {
        name.push_str(&format!("{byte:02x}"));
    }
    name
}

pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
    let store = store().ok_or("Nothing can be locked: the keyring could not be reached.")?;
    let name = sealed_name(plain);
    store.write(&name, plain)?;
    Ok(name.into_bytes())
}

pub fn unseal(sealed: &[u8]) -> Result<Vec<u8>, String> {
    let name = std::str::from_utf8(sealed).map_err(|_| "That was not sealed here.")?;
    if !name.starts_with("sealed-") {
        return Err("That was not sealed here.".into());
    }
    store()
        .and_then(|store| store.read(name))
        .ok_or_else(|| "That cannot be unlocked here.".into())
}
