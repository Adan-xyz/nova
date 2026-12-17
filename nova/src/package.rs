use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const MANIFEST: &str = "hoshinova";
pub const LOCK: &str = "hoshinova.lock";

#[derive(Clone)]
enum Source {
    Path(String),
    // want: "" (default branch), "tag:v1" or "rev:abc123"
    Git { url: String, want: String },
}

struct Manifest {
    version: String,
    main: String,
    deps: Vec<(String, Source)>,
}

fn unquote(text: &str) -> &str {
    text.trim().trim_matches('"')
}

// `{ git = "url", tag = "v1" }`
fn source(name: &str, value: &str) -> Result<Source, String> {
    let body = value.trim().trim_start_matches('{').trim_end_matches('}');
    let mut fields = HashMap::new();
    for part in body.split(',').filter(|p| !p.trim().is_empty()) {
        let (k, v) = part.split_once('=').ok_or(format!("dependency '{name}': cannot read '{part}'"))?;
        fields.insert(k.trim(), unquote(v).to_string());
    }
    let (path, git) = (fields.remove("path"), fields.remove("git"));
    let (tag, rev) = (fields.remove("tag"), fields.remove("rev"));
    if let Some(key) = fields.keys().next() {
        return Err(format!("dependency '{name}': unknown key '{key}'"));
    }
    match (path, git, tag, rev) {
        (Some(path), None, None, None) => Ok(Source::Path(path)),
        (None, Some(url), tag, rev) if tag.is_none() || rev.is_none() => {
            let want = match (tag, rev) {
                (Some(t), _) => format!("tag:{t}"),
                (_, Some(r)) => format!("rev:{r}"),
                _ => String::new(),
            };
            Ok(Source::Git { url, want })
        }
        _ => Err(format!("dependency '{name}': use `path`, or `git` with `tag` or `rev`")),
    }
}

fn read(dir: &Path) -> Result<Manifest, String> {
    let file = dir.join(MANIFEST);
    let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut m = Manifest { version: "0.0.0".into(), main: "src/main.nova".into(), deps: Vec::new() };
    let mut section = "";
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("{}: cannot read '{line}'", file.display()));
        };
        match (section, key.trim()) {
            ("", "version") => m.version = unquote(value).into(),
            ("", "main") => m.main = unquote(value).into(),
            ("[dependencies]", name) => m.deps.push((name.into(), source(name, value)?)),
            _ => {}
        }
    }
    Ok(m)
}

// (url, want) -> commit, as recorded by the last run
fn locked(root: &Path) -> HashMap<(String, String), String> {
    let mut pins = HashMap::new();
    let text = fs::read_to_string(root.join(LOCK)).unwrap_or_default();
    for block in text.split("[[package]]") {
        let field = |key: &str| {
            block.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == key).then(|| unquote(v).to_string())
            })
        };
        if let (Some(url), Some(want), Some(commit)) = (field("git"), field("want"), field("commit")) {
            pins.insert((url, want), commit);
        }
    }
    pins
}

fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        // no transports that can run arbitrary commands
        .env("GIT_ALLOW_PROTOCOL", "https:ssh:git:file")
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

// Returns the checkout folder and its commit, cloning only when needed
fn fetch(cache: &Path, url: &str, want: &str, pin: Option<&String>) -> Result<(PathBuf, String), String> {
    let key: String = url.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let is_hex = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit());
    if let Some(commit) = pin {
        if !is_hex(commit) {
            return Err(format!("{LOCK}: bad commit '{commit}'"));
        }
        let dir = cache.join(format!("{key}-{commit}"));
        if dir.is_dir() {
            return Ok((dir, commit.clone()));
        }
    }
    let reference = match (pin, want.split_once(':')) {
        (Some(commit), _) => Some(commit.clone()),
        (None, Some(("tag", tag))) => Some(format!("refs/tags/{tag}")),
        (None, Some(("rev", rev))) if is_hex(rev) => Some(rev.to_string()),
        (None, None) => None,
        _ => return Err(format!("bad `rev` or `tag` for {url}")),
    };

    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let tmp = cache.join(format!("tmp-{}-{key}", std::process::id()));
    fs::remove_dir_all(&tmp).ok();
    let tmp_text = tmp.to_str().ok_or("cache path is not valid text")?;
    println!("Fetching {url}");
    let result = git(&["clone", "--quiet", "--", url, tmp_text]).and_then(|_| {
        if let Some(r) = &reference {
            git(&["-C", tmp_text, "checkout", "--quiet", "--detach", r])?;
        }
        git(&["-C", tmp_text, "rev-parse", "HEAD"])
    });
    let commit = match result {
        Ok(commit) => commit,
        Err(e) => {
            fs::remove_dir_all(&tmp).ok();
            return Err(format!("{url}: {e}"));
        }
    };
    let dir = cache.join(format!("{key}-{commit}"));
    if dir.is_dir() {
        fs::remove_dir_all(&tmp).ok();
    } else {
        fs::rename(&tmp, &dir).map_err(|e| e.to_string())?;
    }
    Ok((dir, commit))
}

/// Reads the project in `root`, fetches dependencies, writes the lock file,
/// and returns the main file plus the main file of every dependency.
pub fn resolve(root: &Path) -> Result<(PathBuf, HashMap<String, PathBuf>), String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    resolve_with(root, &PathBuf::from(home).join(".nova/git"), false)
}

/// Like `resolve`, but ignores the pinned commits. The old lock file
/// stays untouched unless everything succeeds.
pub fn update(root: &Path) -> Result<(), String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    resolve_with(root, &PathBuf::from(home).join(".nova/git"), true).map(|_| ())
}

/// `nova add <url or folder> [tag]`: writes the dependency and fetches it.
/// Returns the name to use in `import`.
pub fn add(root: &Path, spec: &str, tag: Option<&str>) -> Result<String, String> {
    let is_git = spec.contains("://") || spec.starts_with("git@");
    let name = spec
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".git")
        .to_string();
    let bad = |s: &str| s.contains(['"', '\n', ',', '}']);
    if name.is_empty() || name.starts_with('.') || name.contains(['=', '#', '[', ' ']) {
        return Err(format!("cannot take a package name from '{spec}'"));
    }
    if bad(spec) || tag.is_some_and(bad) {
        return Err("the url and tag cannot contain quotes, commas, '}' or new lines".into());
    }
    let entry = match (is_git, tag) {
        (true, Some(tag)) => format!("{name} = {{ git = \"{spec}\", tag = \"{tag}\" }}"),
        (true, None) => format!("{name} = {{ git = \"{spec}\" }}"),
        (false, None) => format!("{name} = {{ path = \"{spec}\" }}"),
        (false, Some(_)) => return Err("a tag only works with a git url".into()),
    };

    if read(root)?.deps.iter().any(|(n, _)| *n == name) {
        return Err(format!("'{name}' is already a dependency"));
    }
    let file = root.join(MANIFEST);
    let old = fs::read_to_string(&file).map_err(|e| format!("{MANIFEST}: {e}"))?;
    let mut lines: Vec<&str> = old.lines().collect();
    match lines.iter().position(|l| l.trim() == "[dependencies]") {
        Some(at) => lines.insert(at + 1, &entry),
        None => lines.extend(["", "[dependencies]", entry.as_str()]),
    }
    fs::write(&file, lines.join("\n") + "\n").map_err(|e| format!("{MANIFEST}: {e}"))?;
    if let Err(e) = resolve(root) {
        fs::write(&file, &old).ok(); // undo: the dependency does not work
        return Err(e);
    }
    Ok(name)
}

fn resolve_with(root: &Path, cache: &Path, fresh: bool) -> Result<(PathBuf, HashMap<String, PathBuf>), String> {
    let project = read(root).map_err(|e| format!("{e} (run `nova init` first)"))?;
    let pins = if fresh { HashMap::new() } else { locked(root) };
    let mut mains = HashMap::new();
    let mut dirs: HashMap<String, PathBuf> = HashMap::new();
    let mut lock = BTreeMap::new();
    // parent folder, is the parent from git, name, source
    let mut queue: Vec<(PathBuf, bool, String, Source)> =
        project.deps.into_iter().map(|(n, s)| (root.to_path_buf(), false, n, s)).collect();

    while let Some((parent, from_git, name, source)) = queue.pop() {
        let (dir, is_git, entry) = match &source {
            Source::Path(path) => {
                // downloaded code must not point at folders on this device
                if from_git {
                    return Err(format!("'{name}': a git package cannot use `path` dependencies"));
                }
                (parent.join(path), false, format!("path = \"{path}\"\n"))
            }
            Source::Git { url, want } => {
                let (dir, commit) = fetch(cache, url, want, pins.get(&(url.clone(), want.clone())))?;
                (dir, true, format!("git = \"{url}\"\nwant = \"{want}\"\ncommit = \"{commit}\"\n"))
            }
        };
        let dir = dir.canonicalize().map_err(|e| format!("dependency '{name}': {e}"))?;
        if let Some(other) = dirs.get(&name) {
            if *other != dir {
                return Err(format!("two different dependencies are named '{name}'"));
            }
            continue;
        }
        let dep = read(&dir)?;
        let main = dir
            .join(&dep.main)
            .canonicalize()
            .map_err(|e| format!("dependency '{name}': {}: {e}", dep.main))?;
        if is_git && !main.starts_with(&dir) {
            return Err(format!("dependency '{name}': main is outside the package"));
        }
        mains.insert(name.clone(), main);
        dirs.insert(name.clone(), dir.clone());
        lock.insert(name, format!("version = \"{}\"\n{entry}", dep.version));
        queue.extend(dep.deps.into_iter().map(|(n, s)| (dir.clone(), is_git, n, s)));
    }

    let mut text = String::from("# generated by nova, do not edit\n");
    for (name, entry) in &lock {
        text += &format!("\n[[package]]\nname = \"{name}\"\n{entry}");
    }
    // write beside it, then swap: never leaves a half-written lock
    let tmp = root.join(format!("{LOCK}.tmp"));
    fs::write(&tmp, text)
        .and_then(|_| fs::rename(&tmp, root.join(LOCK)))
        .map_err(|e| format!("{LOCK}: {e}"))?;
    Ok((root.join(project.main), mains))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nova-{name}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        dir
    }

    fn package(dir: &Path, deps: &str, code: &str) {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join(MANIFEST), format!("[dependencies]\n{deps}\n")).unwrap();
        fs::write(dir.join("src/main.nova"), code).unwrap();
    }

    fn commit(repo: &Path) {
        let r = repo.to_str().unwrap();
        git(&["-C", r, "add", "."]).unwrap();
        git(&["-C", r, "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false",
            "commit", "--quiet", "-m", "x"]).unwrap();
    }

    #[test]
    fn add_writes_or_undoes() {
        let base = temp("add");
        let app = base.join("app");
        package(&app, "", "");
        package(&base.join("math"), "", "");
        assert_eq!(add(&app, "../math", None).unwrap(), "math");
        assert!(add(&app, "../math", None).is_err()); // twice
        let before = fs::read_to_string(app.join(MANIFEST)).unwrap();
        assert!(add(&app, "../missing", None).is_err());
        assert_eq!(fs::read_to_string(app.join(MANIFEST)).unwrap(), before);
        fs::remove_dir_all(base).ok();
    }

    #[test]
    fn resolves_path_dependency() {
        let base = temp("path");
        package(&base.join("app"), "math = { path = \"../math\" }", "");
        package(&base.join("math"), "", "");
        let (_, deps) = resolve_with(&base.join("app"), &base.join("cache"), false).unwrap();
        assert!(deps["math"].ends_with("math/src/main.nova"));
        fs::remove_dir_all(base).ok();
    }

    #[test]
    fn git_dependency_stays_pinned() {
        let base = temp("git");
        let (app, lib, cache) = (base.join("app"), base.join("lib"), base.join("cache"));
        package(&lib, "", "1;");
        git(&["init", "--quiet", lib.to_str().unwrap()]).unwrap();
        commit(&lib);
        package(&app, &format!("lib = {{ git = \"file://{}\" }}", lib.display()), "");
        let load = || {
            let (_, deps) = resolve_with(&app, &cache, false).unwrap();
            fs::read_to_string(&deps["lib"]).unwrap()
        };
        assert_eq!(load(), "1;");
        fs::write(lib.join("src/main.nova"), "2;").unwrap();
        commit(&lib);
        assert_eq!(load(), "1;"); // the lock keeps the old commit
        resolve_with(&app, &cache, true).unwrap(); // update
        assert_eq!(load(), "2;");
        // a failed update keeps the old lock
        let before = fs::read_to_string(app.join(LOCK)).unwrap();
        fs::remove_dir_all(&lib).unwrap();
        assert!(resolve_with(&app, &cache, true).is_err());
        assert_eq!(fs::read_to_string(app.join(LOCK)).unwrap(), before);
        fs::remove_dir_all(base).ok();
    }
}
