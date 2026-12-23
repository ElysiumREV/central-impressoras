//! Verificação e instalação de atualizações via GitHub Releases.
//!
//! O programa consulta a release mais recente publicada em [`GITHUB_REPO`],
//! compara a versão usando SemVer e, quando há atualização compatível com o
//! sistema atual, baixa o pacote, confere o SHA-256 (quando `SHA256SUMS.txt`
//! está presente) e substitui o executável atual de forma atômica.

use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use flate2::read::GzDecoder;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tar::Archive;
use ureq::Agent;

/// Repositório oficial no GitHub (`dono/nome`).
pub const GITHUB_REPO: &str = "ElysiumREV/central-impressoras";

/// Versão compilada neste binário.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Nome do arquivo de somas SHA-256 publicado junto com os binários da release.
const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

/// Nome do binário dentro do pacote `.tar.gz`.
const BINARY_NAME: &str = if cfg!(windows) {
    "central-impressoras.exe"
} else {
    "central-impressoras"
};

/// Limite de segurança para o tamanho do pacote baixado (256 MiB).
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("não foi possível consultar atualizações: {0}")]
    Network(String),
    #[error("ainda não há nenhuma versão publicada")]
    NoRelease,
    #[error("versão inválida na release: {0}")]
    InvalidVersion(String),
    #[error("não há pacote automático disponível para {os}/{arch}")]
    UnsupportedPlatform {
        os: &'static str,
        arch: &'static str,
    },
    #[error("a release não contém o arquivo esperado ({0})")]
    AssetNotFound(String),
    #[error(
        "sem permissão para atualizar em {0} — se o programa foi instalado pelo sistema, atualize pelo gerenciador de pacotes"
    )]
    NotWritable(String),
    #[error("o arquivo baixado falhou na verificação de integridade (SHA-256)")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("não foi possível extrair a atualização: {0}")]
    Archive(String),
    #[error("erro ao instalar a atualização: {0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, UpdateError>;

/// Informações sobre uma nova versão disponível no GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Versão normalizada sem o prefixo `v` (ex.: `0.2.0`).
    pub version: String,
    /// Tag original da release (ex.: `v0.2.0`).
    pub tag: String,
    /// Página da release no GitHub.
    pub release_url: String,
    /// Notas da release (markdown simples).
    pub notes: String,
    /// Nome do arquivo que será baixado para esta plataforma.
    pub asset_name: String,
    /// URL direta de download do pacote.
    pub download_url: String,
    /// Tamanho anunciado do pacote, em bytes.
    pub asset_size: Option<u64>,
    /// URL do arquivo `SHA256SUMS.txt`, se existir na release.
    pub checksums_url: Option<String>,
}

/// Resultado da verificação de atualizações.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckResult {
    /// Já está na versão mais recente (ou mais nova que a publicada).
    UpToDate { current: String },
    /// Há uma versão mais nova pronta para baixar.
    Available(ReleaseInfo),
}

/// Etapa atual da instalação, para mostrar progresso na interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateStage {
    Downloading { downloaded: u64, total: Option<u64> },
    Verifying,
    Installing,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
}

/// Nome do arquivo de release esperado para a plataforma atual.
pub fn expected_asset_name() -> Option<&'static str> {
    asset_name_for(env::consts::OS, env::consts::ARCH)
}

fn asset_name_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("central-impressoras-linux-x86_64.tar.gz"),
        ("linux", "aarch64") => Some("central-impressoras-linux-aarch64.tar.gz"),
        ("windows", "x86_64") => Some("central-impressoras-windows-x86_64.zip"),
        _ => None,
    }
}

fn api_agent() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into()
}

fn download_agent() -> Agent {
    Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .build()
        .into()
}

fn user_agent() -> String {
    format!("central-impressoras/{CURRENT_VERSION}")
}

/// Consulta o GitHub Releases e informa se há uma versão mais nova disponível.
///
/// Chamada bloqueante: execute fora da thread principal da interface.
pub fn check_for_update() -> Result<CheckResult> {
    check_for_update_in(GITHUB_REPO, CURRENT_VERSION)
}

/// Variante parametrizada para testes ou forks.
pub fn check_for_update_in(repo: &str, current_version: &str) -> Result<CheckResult> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let response = api_agent()
        .get(&url)
        .header("User-Agent", &user_agent())
        .header("Accept", "application/vnd.github+json")
        .call();

    let mut response = match response {
        Ok(res) => res,
        Err(ureq::Error::StatusCode(404)) => return Err(UpdateError::NoRelease),
        Err(err) => return Err(UpdateError::Network(err.to_string())),
    };

    let release: GithubRelease = response
        .body_mut()
        .read_json()
        .map_err(|err| UpdateError::Network(format!("resposta inesperada do GitHub: {err}")))?;

    evaluate_release(release, current_version, env::consts::OS, env::consts::ARCH)
}

fn parse_version(raw: &str) -> Result<Version> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('v').unwrap_or(trimmed);
    Version::parse(stripped).map_err(|_| UpdateError::InvalidVersion(raw.to_string()))
}

fn evaluate_release(
    release: GithubRelease,
    current_version: &str,
    os: &'static str,
    arch: &'static str,
) -> Result<CheckResult> {
    if release.draft || release.prerelease {
        return Ok(CheckResult::UpToDate {
            current: current_version.to_string(),
        });
    }

    let current = parse_version(current_version)?;
    let latest = parse_version(&release.tag_name)?;

    if latest <= current {
        return Ok(CheckResult::UpToDate {
            current: current.to_string(),
        });
    }

    let asset_name =
        asset_name_for(os, arch).ok_or(UpdateError::UnsupportedPlatform { os, arch })?;

    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| UpdateError::AssetNotFound(asset_name.to_string()))?;

    let checksums_url = release
        .assets
        .iter()
        .find(|a| a.name == CHECKSUMS_ASSET_NAME)
        .map(|a| a.browser_download_url.clone());

    Ok(CheckResult::Available(ReleaseInfo {
        version: latest.to_string(),
        tag: release.tag_name,
        release_url: release.html_url,
        notes: release.body.unwrap_or_default().trim().to_string(),
        asset_name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        asset_size: asset.size,
        checksums_url,
    }))
}

/// Verifica se o executável atual está em um diretório gravável pelo usuário.
///
/// Retorna o caminho resolvido do executável em caso de sucesso.
pub fn can_self_update() -> Result<PathBuf> {
    let exe = env::current_exe().map_err(|err| UpdateError::Io(err.to_string()))?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    ensure_writable_dir(&exe)?;
    Ok(exe)
}

fn ensure_writable_dir(exe_path: &Path) -> Result<()> {
    let dir = exe_path
        .parent()
        .ok_or_else(|| UpdateError::NotWritable(exe_path.display().to_string()))?;

    let probe = dir.join(format!(
        ".central-impressoras-write-probe-{}",
        std::process::id()
    ));

    match File::create(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => Err(UpdateError::NotWritable(dir.display().to_string())),
    }
}

/// Guarda simples que apaga arquivos temporários se algo falhar no meio.
struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().expect("arquivo temporário ainda ativo")
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Baixa, valida e instala a atualização indicada por `release`.
///
/// Chamada bloqueante: execute fora da thread principal da interface.
/// Retorna o caminho do executável atualizado.
pub fn install_update(release: &ReleaseInfo, on_progress: impl Fn(UpdateStage)) -> Result<PathBuf> {
    let exe_path = can_self_update()?;
    let target_dir = exe_path
        .parent()
        .ok_or_else(|| UpdateError::Io("executável sem diretório pai".into()))?;

    let archive_path = target_dir.join(format!(
        ".central-impressoras-download-{}.tmp",
        std::process::id()
    ));
    let archive_guard = TempFileGuard::new(archive_path);

    let actual_sha256 = download_to_file(
        &release.download_url,
        archive_guard.path(),
        release.asset_size,
        &on_progress,
    )?;

    on_progress(UpdateStage::Verifying);
    if let Some(checksums_url) = &release.checksums_url {
        let checksums_body = fetch_text(checksums_url)?;
        if let Some(expected) = find_checksum(&checksums_body, &release.asset_name)
            && !expected.eq_ignore_ascii_case(&actual_sha256)
        {
            return Err(UpdateError::ChecksumMismatch {
                expected: expected.to_string(),
                actual: actual_sha256,
            });
        }
    }

    on_progress(UpdateStage::Installing);
    install_from_archive(archive_guard.path(), &release.asset_name, &exe_path)?;
    Ok(exe_path)
}

fn fetch_text(url: &str) -> Result<String> {
    api_agent()
        .get(url)
        .header("User-Agent", &user_agent())
        .call()
        .map_err(|err| UpdateError::Network(err.to_string()))?
        .body_mut()
        .read_to_string()
        .map_err(|err| UpdateError::Network(err.to_string()))
}

fn download_to_file(
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    on_progress: &impl Fn(UpdateStage),
) -> Result<String> {
    let mut response = download_agent()
        .get(url)
        .header("User-Agent", &user_agent())
        .call()
        .map_err(|err| UpdateError::Network(err.to_string()))?;

    let total = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or(expected_size);

    let mut reader = response.body_mut().as_reader();
    let mut file = File::create(dest).map_err(|err| UpdateError::Io(err.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;

    on_progress(UpdateStage::Downloading { downloaded, total });

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|err| UpdateError::Network(err.to_string()))?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_DOWNLOAD_BYTES {
            return Err(UpdateError::Network(
                "arquivo de atualização excedeu o limite máximo permitido".into(),
            ));
        }
        file.write_all(&buf[..n])
            .map_err(|err| UpdateError::Io(err.to_string()))?;
        hasher.update(&buf[..n]);
        on_progress(UpdateStage::Downloading { downloaded, total });
    }

    file.flush()
        .map_err(|err| UpdateError::Io(err.to_string()))?;

    Ok(hex_encode(&hasher.finalize()))
}

fn install_from_archive(archive_path: &Path, asset_name: &str, exe_path: &Path) -> Result<()> {
    if !asset_name.ends_with(".tar.gz") {
        return Err(UpdateError::Archive(format!(
            "formato de pacote ainda não suportado: {asset_name}"
        )));
    }

    let target_dir = exe_path
        .parent()
        .ok_or_else(|| UpdateError::Io("executável sem diretório pai".into()))?;
    let staged_path = target_dir.join(format!(".central-impressoras-new-{}", std::process::id()));
    let mut staged_guard = TempFileGuard::new(staged_path);

    extract_binary_from_tar_gz(archive_path, BINARY_NAME, staged_guard.path())?;
    set_executable_permissions(staged_guard.path())?;
    replace_executable(staged_guard.path(), exe_path)?;
    staged_guard.disarm();
    Ok(())
}

fn extract_binary_from_tar_gz(
    archive_path: &Path,
    binary_name: &str,
    dest_path: &Path,
) -> Result<()> {
    let file = File::open(archive_path).map_err(|err| UpdateError::Archive(err.to_string()))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);

    let entries = archive
        .entries()
        .map_err(|err| UpdateError::Archive(err.to_string()))?;

    for entry in entries {
        let mut entry = entry.map_err(|err| UpdateError::Archive(err.to_string()))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry
            .path()
            .map_err(|err| UpdateError::Archive(err.to_string()))?;
        if path.file_name().and_then(|n| n.to_str()) == Some(binary_name) {
            let mut out =
                File::create(dest_path).map_err(|err| UpdateError::Io(err.to_string()))?;
            io::copy(&mut entry, &mut out).map_err(|err| UpdateError::Io(err.to_string()))?;
            out.sync_all()
                .map_err(|err| UpdateError::Io(err.to_string()))?;
            return Ok(());
        }
    }

    Err(UpdateError::Archive(format!(
        "binário `{binary_name}` não encontrado dentro do pacote"
    )))
}

fn set_executable_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(|err| UpdateError::Io(err.to_string()))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn replace_executable(staged: &Path, target: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        fs::rename(staged, target).map_err(|err| UpdateError::Io(err.to_string()))
    }
    #[cfg(windows)]
    {
        let backup = old_binary_path(target);
        let _ = fs::remove_file(&backup);
        fs::rename(target, &backup).map_err(|err| UpdateError::Io(err.to_string()))?;
        if let Err(err) = fs::rename(staged, target) {
            let _ = fs::rename(&backup, target);
            return Err(UpdateError::Io(err.to_string()));
        }
        Ok(())
    }
}

fn old_binary_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

/// Remove resquícios de uma atualização anterior (usado no Windows).
pub fn cleanup_old_binary() {
    if let Ok(exe) = env::current_exe() {
        let exe = fs::canonicalize(&exe).unwrap_or(exe);
        let backup = old_binary_path(&exe);
        if backup.exists() {
            let _ = fs::remove_file(backup);
        }
    }
}

/// Inicia uma nova instância do executável atual (já atualizado) com os mesmos argumentos.
///
/// Quem chamar deve encerrar a janela/processo atual logo em seguida.
pub fn restart_current_app() -> io::Result<()> {
    let exe = env::current_exe()?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    Command::new(exe).args(env::args_os().skip(1)).spawn()?;
    Ok(())
}

/// Procura o hash SHA-256 de `asset_name` num arquivo no formato `sha256sum`.
fn find_checksum<'a>(checksums_text: &'a str, asset_name: &str) -> Option<&'a str> {
    for line in checksums_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        // `sha256sum` pode prefixar o nome com `*` (modo binário) ou `./`.
        let clean_name = name
            .trim_start_matches('*')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(name);
        if clean_name == asset_name
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash);
        }
    }
    None
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use tar::Builder;

    fn sample_release(tag: &str, assets: Vec<(&str, &str)>) -> GithubRelease {
        GithubRelease {
            tag_name: tag.into(),
            html_url: format!("https://github.com/{GITHUB_REPO}/releases/tag/{tag}"),
            body: Some("Melhorias gerais".into()),
            draft: false,
            prerelease: false,
            assets: assets
                .into_iter()
                .map(|(name, url)| GithubAsset {
                    name: name.into(),
                    browser_download_url: url.into(),
                    size: Some(1234),
                })
                .collect(),
        }
    }

    #[test]
    fn detects_newer_version_and_checksums() {
        let rel = sample_release(
            "v0.2.0",
            vec![
                (
                    "central-impressoras-linux-x86_64.tar.gz",
                    "https://example.com/app.tar.gz",
                ),
                ("SHA256SUMS.txt", "https://example.com/SHA256SUMS.txt"),
            ],
        );

        let res = evaluate_release(rel, "0.1.0", "linux", "x86_64").unwrap();
        match res {
            CheckResult::Available(info) => {
                assert_eq!(info.version, "0.2.0");
                assert_eq!(info.tag, "v0.2.0");
                assert_eq!(info.download_url, "https://example.com/app.tar.gz");
                assert_eq!(
                    info.checksums_url.as_deref(),
                    Some("https://example.com/SHA256SUMS.txt")
                );
            }
            CheckResult::UpToDate { .. } => panic!("deveria detectar atualização"),
        }
    }

    #[test]
    fn treats_same_or_older_version_as_up_to_date() {
        let rel = sample_release("v0.1.0", vec![]);
        let res = evaluate_release(rel, "0.1.0", "linux", "x86_64").unwrap();
        assert_eq!(
            res,
            CheckResult::UpToDate {
                current: "0.1.0".into()
            }
        );

        let older = sample_release("v0.0.9", vec![]);
        let res = evaluate_release(older, "0.1.0", "linux", "x86_64").unwrap();
        assert_eq!(
            res,
            CheckResult::UpToDate {
                current: "0.1.0".into()
            }
        );
    }

    #[test]
    fn ignores_prereleases_and_drafts() {
        let mut rel = sample_release("v0.3.0-beta.1", vec![]);
        rel.prerelease = true;
        assert!(matches!(
            evaluate_release(rel, "0.1.0", "linux", "x86_64").unwrap(),
            CheckResult::UpToDate { .. }
        ));
    }

    #[test]
    fn parses_sha256sums_formats() {
        let hash = "a".repeat(64);
        let other = "b".repeat(64);
        let text = format!(
            "# comentário\n{other}  outro-arquivo.tar.gz\n{hash}  *dist/central-impressoras-linux-x86_64.tar.gz\n"
        );
        assert_eq!(
            find_checksum(&text, "central-impressoras-linux-x86_64.tar.gz"),
            Some(hash.as_str())
        );
        assert_eq!(find_checksum(&text, "inexistente.tar.gz"), None);
    }

    #[test]
    fn extracts_and_replaces_binary_from_tar_gz() {
        let temp_dir = env::temp_dir().join(format!(
            "central-impressoras-update-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let target_bin = temp_dir.join(BINARY_NAME);
        fs::write(&target_bin, b"versao-antiga").unwrap();

        let archive_path = temp_dir.join("release.tar.gz");
        {
            let file = File::create(&archive_path).unwrap();
            let enc = GzEncoder::new(file, Compression::default());
            let mut tar = Builder::new(enc);
            let payload = b"versao-nova-do-binario";
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, format!("pacote/{BINARY_NAME}"), &payload[..])
                .unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }

        install_from_archive(
            &archive_path,
            "central-impressoras-linux-x86_64.tar.gz",
            &target_bin,
        )
        .unwrap();

        assert_eq!(fs::read(&target_bin).unwrap(), b"versao-nova-do-binario");
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
