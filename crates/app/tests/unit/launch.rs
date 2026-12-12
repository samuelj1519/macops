use super::*;

#[test]
fn prop_preview_matches_command_with_or_without_leading_args() {
    crate::prop_tests::property::check_prop(
        "preview argv",
        1009,
        32,
        |r| {
            (
                r.bool(),
                r.string_from(&['文', 'a', '\t', '\n', ' ', '$', '\\', '\'', '-'], 20),
            )
        },
        |(leading, arg)| {
            let mut launch = Launch::direct("/usr/bin/printf");
            let mut args = vec!["%s\\0".into(), arg.clone(), String::new(), "--".into()];
            if *leading {
                launch.leading = args.drain(..2).collect();
            }
            let expected = launch.command(Path::new("/"), &args).output().unwrap();
            let line = launch.preview(&args);
            let shown = Command::new("/bin/zsh")
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .args(["-fc", &line])
                .output()
                .unwrap();
            if !expected.status.success() || expected != shown {
                return Err(format!("{line:?} {expected:?} {shown:?}"));
            }
            Ok(())
        },
    );
}
