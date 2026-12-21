use crate::integration::Shell;
use base64::Engine as _;

const PWSH: &str = include_str!("pwsh.ps1");
const BASH: &str = include_str!("bash.sh");

/// Composer integration travels as arguments so the workspace host needs no client files.
/// Separate from the optional marks in ordinary terminal tabs.
pub(super) fn inline_launch(program: &str) -> (String, Vec<String>) {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let args = match name {
        "fish" => vec![
            "-i".into(),
            "-C".into(),
            include_str!("fish.fish").replace('\r', ""),
        ],
        "zsh" => vec![
            "-f".into(),
            "-c".into(),
            include_str!("zsh.zsh").replace('\r', ""),
            program.into(),
        ],
        _ => match Shell::of(program) {
            Some(Shell::GitBash) => vec![
                "-c".into(),
                r#"exec "$BASH" --init-file <(printf '%s\n' "$1") -i"#.into(),
                program.into(),
                BASH.replace('\r', ""),
            ],
            Some(Shell::Pwsh | Shell::PowerShell) => {
                let utf16: Vec<u8> = PWSH.encode_utf16().flat_map(u16::to_le_bytes).collect();
                vec![
                    "-NoExit".into(),
                    "-EncodedCommand".into(),
                    base64::engine::general_purpose::STANDARD.encode(utf16),
                ]
            }
            _ => Vec::new(),
        },
    };
    (program.to_owned(), args)
}
