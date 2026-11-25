use std::process::Command;

fn main() {
    benilla_buildstamp::emit();
    // Worktree HEAD and the branch ref must both invalidate the launcher's stamp.
    let git_path = |name: &str| {
        if let Ok(output) = Command::new("git")
            .args(["rev-parse", "--git-path", name])
            .output()
        {
            if output.status.success() {
                println!(
                    "cargo:rerun-if-changed={}",
                    String::from_utf8_lossy(&output.stdout).trim()
                );
            }
        }
    };
    git_path("HEAD");
    git_path("packed-refs");
    if let Ok(output) = Command::new("git")
        .args(["symbolic-ref", "-q", "HEAD"])
        .output()
    {
        if output.status.success() {
            git_path(String::from_utf8_lossy(&output.stdout).trim());
        }
    }
}
