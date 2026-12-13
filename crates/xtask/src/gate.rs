//! Verify the landing tree without touching the contributor's checkout.
use std::{
    error::Error,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git").args(args).current_dir(root).output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn commit(root: &Path, reference: &str) -> Result<String> {
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )
}

fn clean(root: &Path) -> Result<()> {
    if !git(root, &["status", "--porcelain"])?.is_empty() {
        return Err("gate requires a clean committed checkout".into());
    }
    Ok(())
}

fn qualify(root: &Path, base: &str, head: &str) -> Result<String> {
    git(root, &["checkout", "--detach", head])?;
    git(root, &["rebase", "--rebase-merges", base])?;
    let tested = commit(root, "HEAD")?;
    git(root, &["merge-base", "--is-ancestor", base, &tested])?;
    git(root, &["diff", "--check", base, &tested])?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let started = Instant::now();
    super::step(
        &cargo,
        &[
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
        root,
    )?;
    let lint = started.elapsed();
    eprintln!("default Clippy {lint:?}");
    // Use the landing tree's own task runner, including its current size and repository policies.
    super::step(&cargo, &["xtask", "verify"], root)?;
    clean(root)?;
    if commit(root, "HEAD")? != tested {
        return Err("landing HEAD moved during verification".into());
    }
    let tree = git(root, &["rev-parse", "HEAD^{tree}"])?;
    let elapsed = started.elapsed();
    Ok(format!(
        "tip={base}\nsource={head}\ntested={tested}\ntree={tree}\ndiff_check=pass\nclippy_default=pass\nxtask_verify=pass\nclippy_default_ms={}\ntotal_ms={}\n",
        lint.as_millis(),
        elapsed.as_millis()
    ))
}

pub(super) fn run(tip: &str) -> Result<()> {
    let root = super::workspace_root()?;
    clean(&root)?;
    let base = commit(&root, tip)?;
    let head = commit(&root, "HEAD")?;
    let output = Command::new("mktemp")
        .args(["-d", "/tmp/rv-gate-XXXXXXXX"])
        .output()?;
    if !output.status.success() {
        return Err("cannot create private gate directory".into());
    }
    let temp = PathBuf::from(String::from_utf8(output.stdout)?.trim());
    let clone = temp.join("source");
    eprintln!("Temporary gate checkout {}", clone.display());
    super::run_command(
        Command::new("git")
            .args(["clone", "--shared", "--no-checkout", "--"])
            .arg(&root)
            .arg(&clone),
    )?;
    let receipt = qualify(&clone, &base, &head)?;
    clean(&root)?;
    if commit(&root, tip)? != base || commit(&root, "HEAD")? != head {
        return Err("source or tip changed, no gate issued".into());
    }
    let dir =
        PathBuf::from(git(&root, &["rev-parse", "--absolute-git-dir"])?).join("reverie-gates");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{head}-{base}-{}.txt", std::process::id()));
    let mut file = fs::File::create_new(&path)?;
    file.write_all(receipt.as_bytes())?;
    file.sync_all()?;
    println!("Gate receipt {}", path.display());
    fs::remove_dir_all(temp)?;
    Ok(())
}
