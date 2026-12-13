use super::*;
use std::{fs, io::Write, path::Path};
type Pins = BTreeMap<String, String>;

fn read(path: &Path) -> AppResult<Option<Pins>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn load(dir: &Path) -> AppResult<Pins> {
    let path = dir.join("remote-identities.json");
    let backup = dir.join("remote-identities.last-good.json");
    let main = read(&path);
    let last = read(&backup);
    let mut pins =
        match (main, last.as_ref()) {
            (Ok(Some(pins)), _) => pins,
            (Ok(None), Ok(None)) => return Ok(Pins::new()),
            (Err(_) | Ok(None), Ok(Some(pins))) => pins.clone(),
            _ => return Err(AppError::Operation(
                "远端身份文件不可用，无法安全验证。请从已知良好的备份恢复 remote-identities.json。"
                    .into(),
            )),
        };
    if let Ok(Some(last)) = last {
        for (name, guid) in last {
            if pins
                .get(&name)
                .is_some_and(|value| !value.eq_ignore_ascii_case(&guid))
            {
                return Err(AppError::Operation(
                    "远端身份备份不一致，请核对后重试。".into(),
                ));
            }
            pins.insert(name, guid);
        }
    }
    Ok(pins)
}

pub(super) fn expected(
    dir: &Path,
    machine: &str,
    recovery: Option<&str>,
    requested: Option<&str>,
) -> AppResult<Option<String>> {
    let pins = load(dir)?;
    let pinned = pins.get(&machine.to_uppercase()).map(String::as_str);
    let expected = recovery.or(pinned).or(requested);
    if let Some(guid) = expected
        && [pinned, requested]
            .into_iter()
            .flatten()
            .any(|other| !guid.eq_ignore_ascii_case(other))
    {
        return Err(AppError::Operation(
            "远端 MachineGuid 与已记录身份不一致。".into(),
        ));
    }
    Ok(expected.map(str::to_owned))
}

fn publish(path: &Path, data: &[u8]) -> AppResult<()> {
    let stage = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&stage)?;
    let result = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&stage, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&stage);
    }
    Ok(result?)
}

pub(super) fn remember(
    dir: &Path,
    machine: &str,
    guid: &str,
    recovery: Option<&str>,
) -> AppResult<()> {
    let mut pins = load(dir)?;
    if recovery
        .into_iter()
        .chain(pins.get(&machine.to_uppercase()).map(String::as_str))
        .any(|g| !g.eq_ignore_ascii_case(guid))
    {
        return Err(AppError::Operation("连接期间远端身份已发生变化。".into()));
    }
    pins.insert(machine.to_uppercase(), guid.to_owned());
    let bytes = serde_json::to_vec_pretty(&pins)?;
    publish(&dir.join("remote-identities.last-good.json"), &bytes)?;
    publish(&dir.join("remote-identities.json"), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damaged_main_recovers_without_forgetting_another_machine() {
        let dir = std::env::temp_dir().join(format!(
            "regis-pin-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        remember(&dir, "first", "one", None).unwrap();
        remember(&dir, "second", "two", None).unwrap();
        fs::write(dir.join("remote-identities.json"), b"{").unwrap();
        assert_eq!(
            expected(&dir, "FIRST", None, None).unwrap().as_deref(),
            Some("one")
        );
        assert!(expected(&dir, "second", None, Some("wrong")).is_err());
        remember(&dir, "third", "three", None).unwrap();
        assert_eq!(
            expected(&dir, "second", None, None).unwrap().as_deref(),
            Some("two")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
