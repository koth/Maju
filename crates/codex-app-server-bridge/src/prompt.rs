use codex_app_server_protocol::UserInput;
use workspace_model::UserPromptContent;

/// Convert Kodex prompt content to the official app-server input union. The
/// attachment cache has already replaced image data where necessary; this edge
/// only performs protocol conversion and workspace-safe reference expansion.
pub fn prompt_to_user_input(
    prompt: Vec<UserPromptContent>,
    workspace_root: &str,
) -> anyhow::Result<Vec<UserInput>> {
    let mut input = Vec::new();
    for content in prompt {
        input.extend(content_to_user_input(content, workspace_root)?);
    }
    Ok(input)
}

fn content_to_user_input(
    content: UserPromptContent,
    workspace_root: &str,
) -> anyhow::Result<Vec<UserInput>> {
    match content {
        UserPromptContent::Text { text } => {
            let text = text.trim().to_string();
            Ok((!text.is_empty())
                .then(|| vec![text_input(text)])
                .unwrap_or_default())
        }
        UserPromptContent::Image {
            data, mime_type, ..
        } => Ok(vec![UserInput::Image {
            url: format!("data:{mime_type};base64,{data}"),
            detail: None,
        }]),
        UserPromptContent::File {
            data,
            text,
            name,
            uri,
            ..
        } => {
            let uri = uri.unwrap_or_else(|| attachment_uri(&name));
            if let Some(text) = text {
                Ok(vec![text_input(format!(
                    "[@{name}]({uri})\n<context ref=\"{uri}\">\n{text}\n</context>"
                ))])
            } else {
                // Match codex-acp's existing behavior: binary embedded
                // resources were not converted into Codex UserInput. Image
                // attachments use the dedicated variant above instead.
                let _ = data;
                Ok(Vec::new())
            }
        }
        UserPromptContent::WorkspaceFile {
            path,
            start_line,
            end_line,
        } => {
            let Some((mention, content, uri)) =
                acp_core::runtime::workspace_reference_to_text_parts(
                    workspace_root,
                    &path,
                    start_line,
                    end_line,
                )?
            else {
                return Ok(Vec::new());
            };
            if uri.is_empty() {
                return Ok(vec![text_input(mention)]);
            }
            let name = path
                .replace('\\', "/")
                .split('/')
                .next_back()
                .unwrap_or(path.as_str())
                .to_string();
            Ok(vec![
                text_input(mention),
                text_input(format!(
                    "[@{name}]({uri})\n<context ref=\"{uri}\">\n{content}\n</context>"
                )),
            ])
        }
    }
}

fn text_input(text: String) -> UserInput {
    UserInput::Text {
        text,
        text_elements: Vec::new(),
    }
}

fn attachment_uri(name: &str) -> String {
    let safe_name = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let safe_name = safe_name.trim_matches('_');
    format!(
        "attachment://{}",
        if safe_name.is_empty() {
            "file"
        } else {
            safe_name
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn converts_text_images_and_embedded_files() {
        let input = prompt_to_user_input(
            vec![
                UserPromptContent::text("  inspect this  "),
                UserPromptContent::image("aGVsbG8=", "image/png", Some("dot.png".into())),
                UserPromptContent::File {
                    data: None,
                    text: Some("fn main() {}".into()),
                    mime_type: Some("text/rust".into()),
                    name: "main.rs".into(),
                    uri: Some("file:///tmp/main.rs".into()),
                },
            ],
            "/tmp",
        )
        .unwrap();
        assert_eq!(input.len(), 3);
        assert_eq!(
            input[0],
            UserInput::Text {
                text: "inspect this".into(),
                text_elements: Vec::new()
            }
        );
        assert_eq!(
            input[1],
            UserInput::Image {
                url: "data:image/png;base64,aGVsbG8=".into(),
                detail: None
            }
        );
        match &input[2] {
            UserInput::Text { text, .. } => {
                assert!(text.contains("[@main.rs](file:///tmp/main.rs)"));
                assert!(text.contains("fn main() {}"));
            }
            other => panic!("expected text context, got {other:?}"),
        }
    }

    #[test]
    fn expands_workspace_ranges_and_rejects_escape() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("lib.rs"), "one\ntwo\nthree\n").unwrap();
        let input = prompt_to_user_input(
            vec![UserPromptContent::workspace_file(
                "lib.rs",
                Some(2),
                Some(3),
            )],
            root.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(input.len(), 2);
        match &input[0] {
            UserInput::Text { text, .. } => assert_eq!(text, "@lib.rs#L2-L3"),
            other => panic!("expected mention, got {other:?}"),
        }
        match &input[1] {
            UserInput::Text { text, .. } => {
                assert!(text.contains("two\nthree"));
                assert!(!text.contains("one"));
            }
            other => panic!("expected context, got {other:?}"),
        }
        assert!(
            prompt_to_user_input(
                vec![UserPromptContent::workspace_file("../outside", None, None)],
                root.to_str().unwrap(),
            )
            .is_err()
        );
    }

    #[test]
    fn empty_text_and_binary_resources_are_omitted() {
        let input = prompt_to_user_input(
            vec![
                UserPromptContent::text(" \n"),
                UserPromptContent::File {
                    data: Some("AAAA".into()),
                    text: None,
                    mime_type: Some("application/octet-stream".into()),
                    name: "blob.bin".into(),
                    uri: None,
                },
            ],
            "/tmp",
        )
        .unwrap();
        assert!(input.is_empty());
    }
}
