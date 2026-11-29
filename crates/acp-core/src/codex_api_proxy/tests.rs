use super::*;

#[test]
fn converts_responses_request_to_chat_payload() {
    let payload = json!({
        "model": "glm-5.1",
        "instructions": "base instructions",
        "input": [
            {
                "type": "message",
                "role": "developer",
                "content": [{ "type": "input_text", "text": "dev instructions" }]
            },
            {
                "role": "user",
                "content": [{ "type": "input_text", "text": "hello" }]
            },
            {
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "hi" }],
                "reasoning_content": "previous thinking"
            },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "list_files",
                "arguments": "{\"path\":\".\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "file list"
            }
        ],
        "tools": [{
            "type": "function",
            "name": "list_files",
            "description": "List files",
            "parameters": { "type": "object", "properties": {} }
        }],
        "stream": true
    });

    let chat = responses_payload_to_chat_payload(payload, "timiai", "test-session").unwrap();

    assert_eq!(chat["model"], "glm-5.1");
    assert_eq!(chat["stream"], true);
    assert_eq!(chat["messages"][0]["role"], "system");
    assert_eq!(chat["messages"][0]["content"], "base instructions");
    assert_eq!(chat["messages"][1]["role"], "system");
    assert_eq!(chat["messages"][1]["content"], "dev instructions");
    assert_eq!(chat["messages"][2]["role"], "user");
    assert_eq!(chat["messages"][2]["content"], "hello");
    // The assistant text/reasoning and its function_call are one merged
    // assistant message (Anthropic-friendly: no adjacent assistant pair).
    assert_eq!(chat["messages"][3]["role"], "assistant");
    assert_eq!(chat["messages"][3]["content"], "hi");
    assert_eq!(
        chat["messages"][3]["reasoning_content"],
        "previous thinking"
    );
    assert_eq!(chat["messages"][3]["tool_calls"][0]["id"], "call_1");
    assert_eq!(chat["messages"][4]["role"], "tool");
    assert_eq!(chat["messages"][4]["tool_call_id"], "call_1");
    assert_eq!(chat["tools"][0]["function"]["name"], "list_files");
    assert_eq!(chat["tool_choice"], "auto");
}

#[test]
fn chat_conversion_carries_reasoning_effort_to_openai_style_upstreams() {
    let payload = json!({
        "model": "gpt-5.5",
        "input": "hello",
        "reasoning": { "effort": "high" },
        "stream": false
    });

    let chat = responses_payload_to_chat_payload(payload, "commandcode", "test-session").unwrap();

    assert_eq!(chat["reasoning_effort"], "high");
}

#[test]
fn chat_conversion_drops_none_effort_and_reads_legacy_top_level_effort() {
    // `none` disables thinking; OpenAI-compatible chat endpoints do not accept
    // a `none` effort value, so the field is omitted.
    let payload = json!({
        "model": "gpt-5.5",
        "input": "hi",
        "reasoning": { "effort": "none" }
    });
    let chat = responses_payload_to_chat_payload(payload, "commandcode", "test-session").unwrap();
    assert!(chat.get("reasoning_effort").is_none());

    // Legacy top-level `reasoning_effort` is honored as a fallback.
    let payload = json!({
        "model": "gpt-5.5",
        "input": "hi",
        "reasoning_effort": "medium"
    });
    let chat = responses_payload_to_chat_payload(payload, "xiaomi_mimo", "test-session").unwrap();
    assert_eq!(chat["reasoning_effort"], "medium");
}

#[test]
fn kimi_chat_payload_swaps_reasoning_effort_for_output_config() {
    let value = json!([
        {
            "model": "kimi-for-coding",
            "provider": "kimi_code",
            "reasoning_effort": "high"
        }
    ]);
    configure_codex_api_proxy_model_provider_map(&value.to_string());

    let payload = json!({
        "model": "kimi-for-coding",
        "input": "hi",
        "reasoning": { "effort": "high" }
    });
    let chat = responses_payload_to_chat_payload(payload, "kimi_code", "test-session").unwrap();
    assert_eq!(chat["reasoning_effort"], "high");

    let normalized = normalize_chat_payload_for_provider(chat, "kimi_code", "test-session");
    // KimiCode speaks Anthropic-style `output_config.effort`, not the
    // OpenAI-style `reasoning_effort`.
    assert!(normalized.get("reasoning_effort").is_none());
    assert_eq!(normalized["output_config"]["effort"], "high");

    clear_codex_api_proxy_model_provider_map();
}

/// Streaming chat-completions requests must carry `stream_options.include_usage`
/// so OpenAI-compatible upstreams (grok/xAI, deepseek, kimi, ...) emit a usage
/// chunk in the stream. Without it the converter surfaces zero tokens and no
/// generation speed in Settings → 用量.
#[test]
fn streaming_chat_payload_requests_usage_in_stream() {
    let payload = json!({
        "model": "grok-code",
        "input": [{
            "type": "message",
            "role": "user",
            "content": [{ "type": "input_text", "text": "hi" }]
        }],
        "stream": true
    });

    let chat =
        responses_payload_to_chat_payload(payload, "custom_ocgo_msg", "test-session").unwrap();
    assert_eq!(chat["stream"], true);
    assert_eq!(chat["stream_options"]["include_usage"], true);
}

/// Non-streaming requests must NOT add `stream_options` (the field is only
/// meaningful for streaming responses and could confuse some upstreams).
#[test]
fn non_streaming_chat_payload_omits_stream_options() {
    let payload = json!({
        "model": "grok-code",
        "input": [{
            "type": "message",
            "role": "user",
            "content": [{ "type": "input_text", "text": "hi" }]
        }],
        "stream": false
    });

    let chat =
        responses_payload_to_chat_payload(payload, "custom_ocgo_msg", "test-session").unwrap();
    assert_eq!(chat["stream"], false);
    assert!(chat.get("stream_options").is_none());
}

#[test]
fn converts_responses_namespace_tools_to_chat_function_tools() {
    let payload = json!({
        "model": "deepseek-v4-pro",
        "input": [{ "role": "user", "content": "search the web" }],
        "tools": [{
            "type": "namespace",
            "name": "mcp__kodex_web_tools",
            "description": "Kodex web tools.",
            "tools": [
                {
                    "type": "function",
                    "name": "web_search",
                    "description": "Search the web.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string" }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "type": "function",
                    "name": "web_fetch",
                    "description": "Fetch a web page.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "url": { "type": "string" }
                        },
                        "required": ["url"]
                    }
                }
            ]
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();
    let tools = chat["tools"].as_array().unwrap();

    assert_eq!(
        tools[0]["function"]["name"],
        "mcp__kodex_web_tools__web_search"
    );
    assert_eq!(tools[0]["function"]["parameters"]["required"][0], "query");
    assert!(
        tools[0]["function"]["description"]
            .as_str()
            .unwrap()
            .contains("Namespace `mcp__kodex_web_tools`")
    );
    assert_eq!(
        tools[1]["function"]["name"],
        "mcp__kodex_web_tools__web_fetch"
    );
    assert_eq!(chat["tool_choice"], "auto");

    let anthropic = chat_payload_to_anthropic_payload(chat, false);
    assert_eq!(
        anthropic["tools"][0]["name"],
        "mcp__kodex_web_tools__web_search"
    );
}

#[test]
fn converts_namespaced_responses_tool_call_history_to_flat_chat_tool_call() {
    let payload = json!({
        "model": "deepseek-v4-pro",
        "input": [
            {
                "type": "function_call",
                "call_id": "call_web",
                "namespace": "mcp__kodex_web_tools",
                "name": "web_search",
                "arguments": "{\"query\":\"latest rust\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_web",
                "output": "{\"results\":[]}"
            },
            { "role": "user", "content": "continue" }
        ],
        "tools": [{
            "type": "namespace",
            "name": "mcp__kodex_web_tools",
            "description": "Kodex web tools.",
            "tools": [{
                "type": "function",
                "name": "web_search",
                "description": "Search the web.",
                "parameters": { "type": "object", "properties": {} }
            }]
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();

    assert_eq!(chat["messages"][0]["tool_calls"][0]["id"], "call_web");
    assert_eq!(
        chat["messages"][0]["tool_calls"][0]["function"]["name"],
        "mcp__kodex_web_tools__web_search"
    );
    assert_eq!(chat["messages"][1]["tool_call_id"], "call_web");
}

#[test]
fn parallel_tool_outputs_collapse_into_single_anthropic_user_message() {
    // When an assistant turn emits several function_call items followed by
    // their function_call_output items, the chat layer merges the calls into a
    // single assistant message but keeps each output as a separate `tool`
    // message. The Anthropic Messages API requires strict user/assistant
    // alternation and forbids two consecutive `user` messages. Naively mapping
    // each `tool` message to its own `user`/tool_result message produced
    // user->user sequences that violate the spec and confuse long-context
    // models into ending the turn early. The converter must coalesce adjacent
    // tool_result blocks into one `user` message.
    let payload = json!({
        "model": "minimax-m3",
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "go" }] },
            {
                "type": "function_call",
                "call_id": "call_a",
                "name": "read_file",
                "arguments": "{\"path\":\"a\"}"
            },
            {
                "type": "function_call",
                "call_id": "call_b",
                "name": "read_file",
                "arguments": "{\"path\":\"b\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_a",
                "output": "body-a"
            },
            {
                "type": "function_call_output",
                "call_id": "call_b",
                "output": "body-b"
            },
            {
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "done both" }]
            }
        ],
        "tools": [{
            "type": "function",
            "name": "read_file",
            "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
        }]
    });

    let chat =
        responses_payload_to_chat_payload(payload, "custom_ocgo_msg", "test-session").unwrap();
    let anthropic = chat_payload_to_anthropic_payload(chat, false);

    let roles: Vec<&str> = anthropic["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();

    // Expected: user, assistant(tool_use x2), user(tool_result x2), assistant
    assert_eq!(roles, vec!["user", "assistant", "user", "assistant"]);

    // Both tool_results land in the single coalesced user message.
    let tool_results = &anthropic["messages"][2]["content"];
    assert_eq!(tool_results.as_array().unwrap().len(), 2);
    assert_eq!(tool_results[0]["type"], "tool_result");
    assert_eq!(tool_results[0]["tool_use_id"], "call_a");
    assert_eq!(tool_results[1]["tool_use_id"], "call_b");
}

#[test]
fn consecutive_assistant_text_messages_are_not_dropped() {
    // Two adjacent assistant text turns in the Responses history (no tool
    // call between them) must not lose the second message's text; they
    // belong to the same coalesced assistant message.
    let payload = json!({
        "model": "minimax-m3",
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "q" }] },
            {
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "first" }]
            },
            {
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "second" }]
            }
        ]
    });

    let chat =
        responses_payload_to_chat_payload(payload, "custom_ocgo_msg", "test-session").unwrap();

    let roles: Vec<&str> = chat["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, vec!["user", "assistant"]);

    // Both texts survive in the single assistant message.
    let content = chat["messages"][1]["content"].as_str().unwrap();
    assert!(content.contains("first"));
    assert!(content.contains("second"));
}

#[test]
fn full_responses_to_anthropic_chain_enforces_strict_alternation() {
    // End-to-end: a realistic agentic tail (two assistant turns each with
    // text + a tool call and its output) must reach the Anthropic Messages
    // layer as a strictly alternating user/assistant sequence. Before the
    // fixes this produced adjacent assistant pairs (text vs tool_calls) and
    // adjacent user pairs (parallel tool outputs) that made long-context
    // models end the turn early.
    let payload = json!({
        "model": "minimax-m3",
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "go" }] },
            {
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "turn1 text" }]
            },
            {
                "type": "function_call",
                "call_id": "c1",
                "name": "read_file",
                "arguments": "{\"path\":\"a\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "c1",
                "output": "a-body"
            },
            {
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "turn2 text" }]
            },
            {
                "type": "function_call",
                "call_id": "c2",
                "name": "read_file",
                "arguments": "{\"path\":\"b\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "c2",
                "output": "b-body"
            }
        ],
        "tools": [{
            "type": "function",
            "name": "read_file",
            "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
        }]
    });

    let chat =
        responses_payload_to_chat_payload(payload, "custom_ocgo_msg", "test-session").unwrap();
    let anthropic = chat_payload_to_anthropic_payload(chat, false);

    let roles: Vec<&str> = anthropic["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();

    // user, assistant(text+tool_use), user(tool_result), assistant(text+tool_use), user(tool_result)
    assert_eq!(
        roles,
        vec!["user", "assistant", "user", "assistant", "user"]
    );
}

#[test]
fn assistant_text_then_tool_call_stays_one_chat_assistant_message() {
    // In the Responses format an assistant turn is represented as a `message`
    // item (its text/reasoning) followed by one or more `function_call` items.
    // Mapping each to a separate Chat Completions assistant message produced
    // assistant->assistant sequences; they must be merged into a single
    // assistant message carrying both the text content and the tool_calls.
    let payload = json!({
        "model": "minimax-m3",
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "go" }] },
            {
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "I'll read it" }]
            },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"path\":\"a\"}"
            }
        ],
        "tools": [{
            "type": "function",
            "name": "read_file",
            "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
        }]
    });

    let chat =
        responses_payload_to_chat_payload(payload, "custom_ocgo_msg", "test-session").unwrap();

    // user, assistant(text+tool_calls) — exactly two messages, no
    // adjacent assistant pair.
    let roles: Vec<&str> = chat["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, vec!["user", "assistant"]);

    // The single assistant message carries both the text and the tool_call.
    let assistant = &chat["messages"][1];
    assert_eq!(assistant["content"], "I'll read it");
    assert_eq!(assistant["tool_calls"][0]["id"], "call_1");
    assert_eq!(assistant["tool_calls"][0]["function"]["name"], "read_file");
}

#[test]
fn converts_responses_image_input_to_chat_image_content() {
    let payload = json!({
        "model": "glm-5.1",
        "input": [{
            "type": "message",
            "role": "user",
            "content": [
                { "type": "input_text", "text": "what is this?" },
                { "type": "input_image", "image_url": "data:image/png;base64,aW1n" }
            ]
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "kimi_code", "test-session").unwrap();

    assert_eq!(chat["messages"][0]["role"], "user");
    assert_eq!(chat["messages"][0]["content"][0]["type"], "text");
    assert_eq!(chat["messages"][0]["content"][0]["text"], "what is this?");
    assert_eq!(chat["messages"][0]["content"][1]["type"], "image_url");
    assert_eq!(
        chat["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,aW1n"
    );
}

#[test]
fn converts_apply_patch_custom_tool_to_chat_function_tool() {
    let patch = "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-old\n+new\n*** End Patch";
    let payload = json!({
        "model": "gpt-5.5",
        "input": [
            { "role": "user", "content": "edit" },
            {
                "type": "custom_tool_call",
                "call_id": "call_patch",
                "name": "apply_patch",
                "input": patch
            },
            {
                "type": "custom_tool_call_output",
                "call_id": "call_patch",
                "output": "Done"
            }
        ],
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Use the `apply_patch` tool to edit files.",
            "format": { "type": "grammar", "syntax": "lark", "definition": "start: begin_patch" }
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "timiai", "test-session").unwrap();

    assert_eq!(
        chat["tools"][0]["function"]["parameters"]["properties"]["patch"]["type"],
        "string"
    );
    assert_eq!(
        chat["messages"][1]["tool_calls"][0]["function"]["name"],
        "apply_patch"
    );
    let arguments = chat["messages"][1]["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .unwrap();
    let arguments: Value = serde_json::from_str(arguments).unwrap();
    assert_eq!(arguments["patch"], patch);
    assert_eq!(chat["messages"][2]["role"], "tool");
    assert_eq!(chat["messages"][2]["tool_call_id"], "call_patch");
}

#[test]
fn kimi_code_expands_apply_patch_tool_to_claude_style_edit_tools() {
    let payload = json!({
        "model": "kimi-for-coding",
        "input": [{ "role": "user", "content": "edit" }],
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Use the `apply_patch` tool to edit files.",
            "format": { "type": "grammar", "syntax": "lark", "definition": "start: begin_patch" }
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "kimi_code", "test-session").unwrap();
    let tool_names = chat["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(
        tool_names,
        vec!["Edit", "MultiEdit", "Write", "apply_patch"]
    );

    let anthropic = chat_payload_to_anthropic_payload(chat, false);
    let anthropic_tool_names = anthropic["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        anthropic_tool_names,
        vec!["Edit", "MultiEdit", "Write", "apply_patch"]
    );
}

#[test]
fn non_gpt_models_expand_apply_patch_tool_and_get_bridge_instructions() {
    let payload = json!({
        "model": "deepseek-v4-pro",
        "instructions": "base instructions",
        "input": [{ "role": "user", "content": "edit" }],
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Use the `apply_patch` tool to edit files.",
            "format": { "type": "grammar", "syntax": "lark", "definition": "start: begin_patch" }
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();
    let tool_names = chat["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(
        tool_names,
        vec!["Edit", "MultiEdit", "Write", "apply_patch"]
    );
    assert_eq!(chat["messages"][0]["content"], "base instructions");
    assert_eq!(
        chat["messages"][1]["content"],
        NON_GPT_EDIT_BRIDGE_INSTRUCTIONS
    );
    assert_eq!(chat["messages"][2]["role"], "user");

    let anthropic = chat_payload_to_anthropic_payload(chat, false);
    let system = anthropic["system"].as_str().unwrap();
    assert!(system.contains("base instructions"));
    assert!(system.contains(NON_GPT_EDIT_BRIDGE_INSTRUCTIONS));
}

#[test]
fn gpt_models_keep_apply_patch_as_the_only_edit_tool() {
    let payload = json!({
        "model": "openai/gpt-5.5",
        "input": [{ "role": "user", "content": "edit" }],
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Use the `apply_patch` tool to edit files.",
            "format": { "type": "grammar", "syntax": "lark", "definition": "start: begin_patch" }
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "timiai", "test-session").unwrap();
    let tool_names = chat["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(tool_names, vec!["apply_patch"]);
    assert_eq!(chat["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn gpt_models_get_shell_tool_instructions() {
    let payload = json!({
        "model": "openai/gpt-5.5",
        "instructions": "base instructions",
        "input": [{ "role": "user", "content": "run validation" }],
        "tools": [{
            "type": "function",
            "name": "bash",
            "description": "Run a shell command in the project workspace.",
            "parameters": {
                "type": "object",
                "properties": {
                    "cmd": { "type": "string" }
                },
                "required": ["cmd"]
            }
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "timiai", "test-session").unwrap();

    assert_eq!(chat["messages"][0]["content"], "base instructions");
    assert_eq!(chat["messages"][1]["role"], "user");
    assert_eq!(chat["tools"][0]["function"]["name"], "bash");
    assert!(
        chat["tools"][0]["function"]["description"]
            .as_str()
            .unwrap()
            .contains(SHELL_TOOL_INSTRUCTIONS)
    );
}

#[test]
fn converts_claude_style_edit_tool_call_to_apply_patch_custom_call() {
    let chat = json!({
        "id": "chatcmpl_1",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_edit",
                    "type": "function",
                    "function": {
                        "name": "Edit",
                        "arguments": serde_json::to_string(&json!({
                            "file_path": "src/lib.rs",
                            "old_string": "old",
                            "new_string": "new"
                        })).unwrap()
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let response = chat_response_to_responses_response(chat, "test-session").unwrap();

    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["name"], "apply_patch");
    let input = response["output"][0]["input"].as_str().unwrap();
    assert!(input.contains("*** Update File: src/lib.rs"));
    assert!(input.contains("-old"));
    assert!(input.contains("+new"));
}

#[test]
fn converts_claude_style_multi_edit_and_write_to_apply_patch() {
    let multi_edit = claude_edit_tool_arguments_to_apply_patch(
        "MultiEdit",
        &json!({
            "file_path": "src/lib.rs",
            "edits": [
                { "old_string": "one", "new_string": "two" },
                { "old_string": "three", "new_string": "four" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    assert!(multi_edit.contains("*** Update File: src/lib.rs"));
    assert!(multi_edit.contains("-one"));
    assert!(multi_edit.contains("+two"));
    assert!(multi_edit.contains("-three"));
    assert!(multi_edit.contains("+four"));

    let write = claude_edit_tool_arguments_to_apply_patch(
        "Write",
        &json!({
            "file_path": "src/new.rs",
            "content": "pub fn probe() {}\n"
        })
        .to_string(),
    )
    .unwrap();
    assert!(write.contains("*** Add File: src/new.rs"));
    assert!(write.contains("+pub fn probe() {}"));
}

#[test]
fn converts_anthropic_edit_tool_use_to_apply_patch_custom_call() {
    let anthropic = json!({
        "id": "msg_1",
        "content": [{
            "type": "tool_use",
            "id": "call_edit",
            "name": "Edit",
            "input": {
                "file_path": "src/lib.rs",
                "old_string": "old",
                "new_string": "new"
            }
        }]
    });

    let response = anthropic_response_to_responses_response(anthropic);

    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["call_id"], "call_edit");
    assert_eq!(response["output"][0]["name"], "apply_patch");
    assert!(
        response["output"][0]["input"]
            .as_str()
            .unwrap()
            .contains("*** Update File: src/lib.rs")
    );
}

#[test]
fn converts_streaming_edit_tool_call_to_apply_patch_custom_call() {
    let arguments = serde_json::to_string(&json!({
        "file_path": "src/lib.rs",
        "old_string": "old",
        "new_string": "new"
    }))
    .unwrap();
    let sse = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({
            "id": "chatcmpl_1",
            "model": "kimi-for-coding",
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_edit",
                        "type": "function",
                        "function": {
                            "name": "Edit",
                            "arguments": arguments
                        }
                    }]
                },
                "finish_reason": null
            }]
        }),
        json!({
            "id": "chatcmpl_1",
            "model": "kimi-for-coding",
            "choices": [{
                "delta": {},
                "finish_reason": "tool_calls"
            }]
        })
    );

    let converted = chat_sse_to_responses_sse(sse.as_bytes());
    let converted = String::from_utf8(converted).unwrap();

    assert!(converted.contains(r#""type":"custom_tool_call""#));
    assert!(converted.contains(r#""name":"apply_patch""#));
    assert!(converted.contains("*** Update File: src/lib.rs"));
}

#[test]
fn deepseek_requests_preserve_upstream_streaming() {
    let payload = json!({
        "model": "deepseek-v4-pro",
        "input": "hello",
        "stream": true
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();

    assert_eq!(chat["stream"], true);
}

#[test]
fn deepseek_uses_responses_endpoint() {
    // DeepSeek speaks the OpenAI Responses protocol natively, so requests are
    // forwarded to the responses endpoint rather than downgraded to
    // chat/completions.
    assert_eq!(
        DEEPSEEK_UPSTREAM_RESPONSES_URL,
        "https://api.deepseek.com/responses"
    );
    // The responses payload must pass through unmodified (no chat/completions
    // downgrade) for the deepseek provider.
    let payload = json!({
        "model": "deepseek-v4-pro",
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
        "stream": true
    });
    let prepared = prepare_responses_payload_for_provider(payload, "deepseek");
    assert_eq!(prepared["stream"], true);
    assert!(prepared.get("input").is_some());
}

#[test]
fn unsupported_provider_aliases_preserve_identity() {
    // Known aliases still canonicalize.
    assert_eq!(normalize_proxy_provider("timi-ai"), "timiai");
    // Unknown / custom_* providers keep their (lowercased) identity instead of
    // collapsing to timiai, so their base_url/api_key are not overwritten.
    assert_eq!(normalize_proxy_provider("unsupported"), "unsupported");
    assert_eq!(normalize_proxy_provider("legacy-gateway"), "legacy-gateway");
    assert_eq!(normalize_proxy_provider("custom_cline"), "custom_cline");
}

#[test]
fn timiai_provider_uses_chat_completions_for_codex_and_native_messages() {
    assert_eq!(normalize_proxy_provider("timi-ai"), "timiai");
    assert_eq!(
        upstream_chat_completions_url("timiai"),
        TIMIAI_CHAT_COMPLETIONS_URL
    );
    assert_eq!(upstream_messages_url("timiai"), TIMIAI_MESSAGES_URL);
    assert!(is_claude_family_model("claude-sonnet-4.6"));
    assert!(is_claude_family_model("anthropic/claude-sonnet-4.6"));
    assert!(!is_claude_family_model("gpt-5.5"));
    assert_eq!(
        proxy_provider_for_model("deepseek-v4-pro", "timiai", &BTreeMap::new()),
        "deepseek"
    );
}

#[test]
fn routes_anthropic_messages_to_chat_completions_for_non_anthropic_models() {
    assert!(!should_bridge_anthropic_messages_to_chat_completions(
        "commandcode",
        "claude-sonnet-4-6"
    ));
    assert!(should_bridge_anthropic_messages_to_chat_completions(
        "commandcode",
        "Qwen/Qwen3.7-Max"
    ));
    assert!(should_bridge_anthropic_messages_to_chat_completions(
        "commandcode",
        "MiniMaxAI/MiniMax-M3"
    ));
    assert!(should_bridge_anthropic_messages_to_chat_completions(
        "deepseek",
        "deepseek-v4-pro"
    ));
    assert!(should_bridge_anthropic_messages_to_chat_completions(
        "kimi_code",
        "kimi-for-coding"
    ));
    assert!(!should_bridge_anthropic_messages_to_chat_completions(
        "kimi_code",
        "claude-sonnet-4-6"
    ));
    assert!(should_bridge_anthropic_messages_to_chat_completions(
        "xiaomi_mimo",
        "MiMo-V2.5-Pro"
    ));
    assert!(should_bridge_anthropic_messages_to_chat_completions(
        "timiai",
        "deepseek-v4-pro-r1"
    ));
    assert!(should_bridge_anthropic_messages_to_chat_completions(
        "timiai", "gpt-5.5"
    ));
    assert!(!should_bridge_anthropic_messages_to_chat_completions(
        "timiai",
        "claude-opus-4.8"
    ));
}

#[test]
fn model_provider_map_overrides_byok_provider_heuristics() {
    let mut map = BTreeMap::new();
    map.insert("claude-sonnet-4-6".to_string(), "commandcode".to_string());
    map.insert("custom-lab-model".to_string(), "kimi_code".to_string());

    assert_eq!(
        proxy_provider_for_model("claude-sonnet-4-6", "xiaomi_mimo", &map),
        "commandcode"
    );
    assert_eq!(
        proxy_provider_for_model("custom-lab-model", "timiai", &map),
        "kimi_code"
    );
    assert_eq!(
        proxy_provider_for_model("Qwen/Qwen3.7-Max", "xiaomi_mimo", &map),
        "commandcode"
    );
}

#[test]
fn model_provider_map_parser_keeps_first_provider_for_duplicate_models() {
    // Only the fully-qualified `model` slug is indexed; the bare display_name
    // is not (so same-named models across providers don't shadow each other).
    let value = json!([
        {
            "model": "deepseek-v4-pro-r1",
            "display_name": "deepseek-v4-pro-r1",
            "provider": "timiai"
        },
        {
            "model": "deepseek-v4-pro-r1",
            "display_name": "deepseek-v4-pro-r1",
            "provider": "commandcode"
        }
    ]);

    let (map, provider_configs, model_reasoning_efforts, duplicate_count) =
        parse_model_provider_map(&value.to_string()).unwrap();

    assert_eq!(
        map.get("deepseek-v4-pro-r1").map(String::as_str),
        Some("timiai")
    );
    assert!(provider_configs.is_empty());
    assert!(model_reasoning_efforts.is_empty());
    assert_eq!(duplicate_count, 1);
}

#[test]
fn model_provider_map_parser_preserves_custom_provider_identity() {
    // A custom provider with a dynamic id (custom_cline) must keep its own
    // identity in both the routing map and provider_configs, instead of being
    // collapsed to "timiai" (which would overwrite the real timiai config and
    // misroute requests).
    let value = json!([
        {
            "model": "kodex-provider/byok/custom_cline/glm-5.2",
            "display_name": "glm-5.2",
            "provider": "custom_cline",
            "base_url": "https://api.cline.bot/api/v1/chat/completions",
            "protocol": "chat_completions"
        }
    ]);

    let (map, provider_configs, model_reasoning_efforts, duplicate_count) =
        parse_model_provider_map(&value.to_string()).unwrap();

    assert_eq!(
        map.get("kodex-provider/byok/custom_cline/glm-5.2")
            .map(String::as_str),
        Some("custom_cline")
    );
    let config = provider_configs
        .get("custom_cline")
        .expect("custom_cline provider config preserved");
    assert_eq!(
        config.base_url,
        "https://api.cline.bot/api/v1/chat/completions"
    );
    assert_eq!(config.protocol, ProxyProviderProtocol::ChatCompletions);
    assert!(provider_configs.get("timiai").is_none());
    assert!(model_reasoning_efforts.is_empty());
    assert_eq!(duplicate_count, 0);
}

#[test]
fn model_provider_map_parser_reads_custom_provider_config() {
    let value = json!([
        {
            "model": "my-model",
            "provider": "custom",
            "base_url": "https://api.example.com/v1/chat/completions",
            "protocol": "chat_completions"
        }
    ]);

    let (map, provider_configs, model_reasoning_efforts, duplicate_count) =
        parse_model_provider_map(&value.to_string()).unwrap();

    assert_eq!(map.get("my-model").map(String::as_str), Some("custom"));
    let config = provider_configs
        .get("custom")
        .expect("custom provider config");
    assert_eq!(
        config.base_url,
        "https://api.example.com/v1/chat/completions"
    );
    assert_eq!(config.protocol, ProxyProviderProtocol::ChatCompletions);
    assert!(model_reasoning_efforts.is_empty());
    assert_eq!(duplicate_count, 0);
}

#[test]
fn model_provider_map_parser_reads_reasoning_effort() {
    let value = json!([
        {
            "model": "kimi-for-coding",
            "display_name": "Kimi for Coding",
            "provider": "kimi_code",
            "reasoning_effort": "medium"
        },
        {
            "model": "kimi-no-think",
            "display_name": "Kimi no think",
            "provider": "kimi_code",
            "reasoning_effort": "none"
        },
        {
            "model": "kimi-default",
            "display_name": "Kimi default",
            "provider": "kimi_code"
        }
    ]);

    let (map, _provider_configs, model_reasoning_efforts, duplicate_count) =
        parse_model_provider_map(&value.to_string()).unwrap();

    assert_eq!(
        map.get("kimi-for-coding").map(String::as_str),
        Some("kimi_code")
    );
    assert_eq!(
        model_reasoning_efforts
            .get("kimi-for-coding")
            .map(String::as_str),
        Some("medium")
    );
    // `none` is still parsed and stored verbatim; the injector decides to drop it.
    assert_eq!(
        model_reasoning_efforts
            .get("kimi-no-think")
            .map(String::as_str),
        Some("none")
    );
    // Entries without reasoning_effort simply carry no effort.
    assert!(model_reasoning_efforts.get("kimi-default").is_none());
    assert_eq!(duplicate_count, 0);
}

#[test]
fn injects_output_config_for_kimi_code_when_effort_configured() {
    let value = json!([
        {
            "model": "kimi-for-coding",
            "display_name": "Kimi for Coding",
            "provider": "kimi_code",
            "reasoning_effort": "medium"
        }
    ]);
    configure_codex_api_proxy_model_provider_map(&value.to_string());

    let payload = json!({
        "model": "kimi-for-coding",
        "messages": [{ "role": "user", "content": "hi" }],
        "stream": false
    });
    let normalized = normalize_chat_payload_for_provider(payload, "kimi_code", "test-session");

    assert_eq!(
        normalized.get("output_config"),
        Some(&json!({ "effort": "medium" }))
    );

    // Non-kimi providers must not receive output_config.
    let other = json!({
        "model": "kimi-for-coding",
        "messages": [{ "role": "user", "content": "hi" }],
        "stream": false
    });
    let other_normalized = normalize_chat_payload_for_provider(other, "deepseek", "test-session");
    assert!(other_normalized.get("output_config").is_none());

    clear_codex_api_proxy_model_provider_map();
}

#[test]
fn omits_output_config_when_effort_is_none_or_unset_for_kimi_code() {
    let value = json!([
        {
            "model": "kimi-no-think",
            "provider": "kimi_code",
            "reasoning_effort": "none"
        },
        {
            "model": "kimi-default",
            "provider": "kimi_code"
        }
    ]);
    configure_codex_api_proxy_model_provider_map(&value.to_string());

    for model in ["kimi-no-think", "kimi-default"] {
        let payload = json!({
            "model": model,
            "messages": [{ "role": "user", "content": "hi" }],
            "stream": false
        });
        let normalized = normalize_chat_payload_for_provider(payload, "kimi_code", "test-session");
        assert!(
            normalized.get("output_config").is_none(),
            "{model} should not receive output_config"
        );
    }

    clear_codex_api_proxy_model_provider_map();
}

#[test]
fn model_provider_map_overrides_safe_byok_encoded_custom_model() {
    let mut map = BTreeMap::new();
    map.insert(
        "kodex-provider/byok/custom/gpt-5.4".to_string(),
        "custom".to_string(),
    );
    map.insert("gpt-5.4".to_string(), "custom".to_string());

    assert_eq!(
        mapped_proxy_provider_for_model("kodex-provider/byok/custom/gpt-5.4", &map).as_deref(),
        Some("custom")
    );
}
#[test]
fn decodes_provider_qualified_model_ids() {
    let model = decode_provider_model_id("kodex-provider/byok/timiai/gpt-5.5").unwrap();

    assert_eq!(model.provider, "timiai");
    assert_eq!(model.model, "gpt-5.5");

    let model =
        decode_provider_model_id("kodex-provider/byok/commandcode/Qwen/Qwen3.7-Max").unwrap();
    assert_eq!(model.provider, "commandcode");
    assert_eq!(model.model, "Qwen/Qwen3.7-Max");
}

#[test]
fn converts_non_claude_anthropic_request_to_timiai_responses_payload() {
    let anthropic = json!({
        "model": "gpt-5.5",
        "max_tokens": 1024,
        "stream": true,
        "system": [{
            "type": "text",
            "text": "You are helpful",
            "cache_control": { "type": "ephemeral" }
        }],
        "messages": [
            { "role": "user", "content": "hello" },
            {
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "call_1",
                    "name": "read_file",
                    "input": { "path": "README.md" }
                }]
            },
            {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call_1",
                    "content": "file body"
                }]
            }
        ],
        "tools": [{
            "name": "read_file",
            "description": "Read a file",
            "input_schema": {
                "type": "object",
                "properties": { "path": { "type": "string" } }
            }
        }],
        "tool_choice": { "type": "auto" }
    });

    let responses = anthropic_payload_to_responses_payload(anthropic);

    assert_eq!(responses["model"], "gpt-5.5");
    assert_eq!(responses["max_output_tokens"], 1024);
    assert_eq!(responses["stream"], true);
    assert_eq!(responses["instructions"], "You are helpful");
    assert_eq!(responses["input"][0]["role"], "user");
    assert_eq!(responses["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(responses["input"][1]["type"], "function_call");
    assert_eq!(responses["input"][1]["name"], "read_file");
    assert_eq!(responses["input"][2]["type"], "function_call_output");
    assert_eq!(responses["tools"][0]["type"], "function");
    assert_eq!(responses["tools"][0]["name"], "read_file");
    assert_eq!(responses["tool_choice"], "auto");
}

#[test]
fn converts_timiai_responses_response_to_anthropic_message() {
    let responses = json!({
        "id": "resp_1",
        "model": "gpt-5.5",
        "output": [
            {
                "type": "message",
                "content": [{ "type": "output_text", "text": "checking" }]
            },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"path\":\"README.md\"}"
            }
        ],
        "usage": { "input_tokens": 12, "output_tokens": 4 }
    });

    let anthropic = responses_response_to_anthropic_response(responses);

    assert_eq!(anthropic["id"], "resp_1");
    assert_eq!(anthropic["model"], "gpt-5.5");
    assert_eq!(anthropic["content"][0]["type"], "text");
    assert_eq!(anthropic["content"][0]["text"], "checking");
    assert_eq!(anthropic["content"][1]["type"], "tool_use");
    assert_eq!(anthropic["content"][1]["id"], "call_1");
    assert_eq!(anthropic["content"][1]["input"]["path"], "README.md");
    assert_eq!(anthropic["stop_reason"], "tool_use");
}

#[test]
fn sanitizes_timiai_responses_payload_extensions() {
    let payload = json!({
        "model": "gpt-5.5",
        "input": [
            {
                "type": "reasoning",
                "summary": [],
                "content": null
            },
            {
                "type": "message",
                "role": "user",
                "content": "hello"
            },
            {
                "type": "message",
                "role": "assistant",
                "phase": "commentary",
                "content": [{ "type": "output_text", "text": "interim note" }]
            },
            {
                "type": "message",
                "role": "assistant",
                "phase": "final_answer",
                "content": [{ "type": "output_text", "text": "final" }]
            }
        ],
        "context_management": { "strategy": "auto" },
        "reasoning": { "effort": "medium" },
        "stream": true
    });

    let sanitized = sanitize_timiai_responses_payload(payload);

    assert!(sanitized.get("context_management").is_none());
    // The reasoning object is preserved so the Responses→chat converter can
    // honor the authored effort on the chat upstream.
    assert_eq!(sanitized["reasoning"]["effort"], "medium");
    assert_eq!(sanitized["model"], "gpt-5.5");
    assert_eq!(sanitized["input"].as_array().unwrap().len(), 2);
    assert_eq!(sanitized["input"][0]["type"], "message");
    assert_eq!(sanitized["input"][0]["content"], "hello");
    assert_eq!(sanitized["input"][1]["phase"], "final_answer");
    assert_eq!(sanitized["stream"], true);
}

#[test]
fn timiai_responses_payload_is_prepared_before_upstream_logging() {
    let payload = json!({
        "model": "gpt-5.5",
        "input": [
            { "type": "reasoning", "summary": [] },
            {
                "type": "message",
                "role": "assistant",
                "phase": "commentary",
                "content": [{ "type": "output_text", "text": "planning" }]
            },
            {
                "type": "message",
                "role": "assistant",
                "phase": "final_answer",
                "content": [{ "type": "output_text", "text": "done" }]
            }
        ],
        "reasoning": { "effort": "medium" }
    });

    let prepared = prepare_responses_payload_for_provider(payload, "timiai");

    assert_eq!(prepared["reasoning"]["effort"], "medium");
    assert_eq!(prepared["input"].as_array().unwrap().len(), 1);
    assert_eq!(prepared["input"][0]["phase"], "final_answer");
    assert_eq!(prepared["input"][0]["content"][0]["text"], "done");
}

#[test]
fn sanitizes_timiai_responses_sse_reasoning_items() {
    let body = concat!(
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"content\":[]}}\n\n",
        "event: response.reasoning_text.delta\n",
        "data: {\"type\":\"response.reasoning_text.delta\",\"delta\":\"hidden\"}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"visible\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"type\":\"reasoning\",\"summary\":[]},{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"visible\"}]}]}}\n\n",
        "data: [DONE]\n\n",
    );

    let mut sanitizer = TimiaiResponsesSseSanitizer::default();
    let mut sanitized = sanitizer.push_chunk(body.as_bytes());
    sanitized.extend(sanitizer.finish());
    let text = String::from_utf8(sanitized).unwrap();

    assert!(!text.contains("response.reasoning_text.delta"));
    assert!(!text.contains("\"type\":\"reasoning\""));
    assert!(text.contains("response.output_text.delta"));
    assert!(text.contains("visible"));
    assert!(text.contains("[DONE]"));
}

#[test]
fn normalizes_timiai_responses_sse_usage_cache_fields() {
    let body = concat!(
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"prompt_tokens\":120,\"prompt_tokens_details\":{\"cached_tokens\":0},\"prompt_cache_hit_tokens\":80,\"completion_tokens\":10,\"completion_tokens_details\":{\"reasoning_tokens\":3},\"total_tokens\":130}}}\n\n",
    );

    let mut sanitizer = TimiaiResponsesSseSanitizer::default();
    let mut sanitized = sanitizer.push_chunk(body.as_bytes());
    sanitized.extend(sanitizer.finish());
    let text = String::from_utf8(sanitized).unwrap();

    // prompt_tokens (120) already includes the cache-hit prefix (80) and is
    // forwarded as-is, matching codex's cache-inclusive input_tokens.
    assert!(text.contains("\"input_tokens\":120"));
    assert!(text.contains("\"output_tokens\":10"));
    assert!(text.contains("\"total_tokens\":130"));
    assert!(text.contains("\"input_tokens_details\":{\"cached_tokens\":80}"));
    assert!(text.contains("\"output_tokens_details\":{\"reasoning_tokens\":3}"));
}

#[test]
fn converts_chat_usage_prompt_cache_hit_tokens_to_cached_input_tokens() {
    let chat = json!({
        "id": "chatcmpl_1",
        "created": 123,
        "model": "deepseek-v4-pro-r1",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "done"
            },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 120,
            "prompt_tokens_details": {
                "cached_tokens": 0
            },
            "prompt_cache_hit_tokens": 96,
            "completion_tokens": 10,
            "total_tokens": 130
        }
    });

    let response = chat_response_to_responses_response(chat, "test-session").unwrap();

    // 120 total prompt tokens already include the 96 cache-hit tokens.
    assert_eq!(response["usage"]["input_tokens"], 120);
    assert_eq!(
        response["usage"]["input_tokens_details"]["cached_tokens"],
        96
    );
    assert_eq!(response["usage"]["output_tokens"], 10);
    assert_eq!(response["usage"]["total_tokens"], 130);
}

#[test]
fn sanitizes_timiai_anthropic_messages_payload_extensions() {
    let payload = json!({
        "model": "claude-opus-4.8",
        "context_management": { "strategy": "auto" },
        "messages": [{ "role": "user", "content": "hello" }],
        "tools": [{ "name": "read_file" }]
    });

    let sanitized = sanitize_timiai_anthropic_messages_payload(payload);

    assert!(sanitized.get("context_management").is_none());
    assert_eq!(sanitized["model"], "claude-opus-4.8");
    assert_eq!(sanitized["messages"][0]["role"], "user");
    assert_eq!(sanitized["tools"][0]["name"], "read_file");
}

#[test]
fn timiai_session_id_is_reused_from_proxy_config() {
    let mut session_ids = BTreeMap::new();
    session_ids.insert("timiai".to_string(), "session-1".to_string());
    let config = CodexApiProxyConfig {
        provider: "timiai".to_string(),
        api_key: "secret".to_string(),
        api_keys: BTreeMap::new(),
        session_ids,
        model_providers: BTreeMap::new(),
        provider_configs: BTreeMap::new(),
        model_reasoning_efforts: BTreeMap::new(),
        project_name: None,
    };

    assert_eq!(
        session_id_for_proxy_provider(&config, "timiai"),
        "session-1"
    );
}

#[test]
fn timiai_authorization_header_uses_saved_key_without_bearer_injection() {
    assert_eq!(
        timiai_authorization_header_value("timiai-secret"),
        "timiai-secret"
    );
    assert_eq!(
        timiai_authorization_header_value("  timiai-secret  "),
        "timiai-secret"
    );
    assert_eq!(
        timiai_authorization_header_value("Bearer timiai-secret"),
        "Bearer timiai-secret"
    );
    assert_eq!(timiai_authorization_log_state("timiai-secret"), "raw_value");
    assert_eq!(
        timiai_authorization_log_state("Bearer timiai-secret"),
        "bearer_value"
    );
}

#[test]
fn timiai_upstream_headers_include_x_api_key() {
    let request = with_timiai_headers(
        reqwest::Client::new().post("http://example.com"),
        " timiai-secret ",
        "session-1",
    )
    .build()
    .unwrap();

    assert_eq!(
        request
            .headers()
            .get("Authorization")
            .and_then(|value| value.to_str().ok()),
        Some("timiai-secret")
    );
    assert_eq!(
        request
            .headers()
            .get("x-api-key")
            .and_then(|value| value.to_str().ok()),
        Some("timiai-secret")
    );
    assert_eq!(
        request
            .headers()
            .get("X-Session-Id")
            .and_then(|value| value.to_str().ok()),
        Some("session-1")
    );
}

#[test]
fn anthropic_messages_base_request_includes_version_header() {
    // Anthropic Messages upstream (`/v1/messages`) rejects requests missing
    // `anthropic-version` with 400 invalid_params. Every native-Anthropic
    // upstream call is built from this helper, so it must always set the
    // header (plus content-type and user-agent).
    let request =
        anthropic_messages_base_request(&reqwest::Client::new(), "http://example.com/v1/messages")
            .build()
            .unwrap();
    let headers = request.headers();
    assert_eq!(
        headers
            .get("anthropic-version")
            .and_then(|v| v.to_str().ok()),
        Some(ANTHROPIC_VERSION_HEADER.1),
    );
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("application/json"),
    );
    assert_eq!(
        headers.get("user-agent").and_then(|v| v.to_str().ok()),
        Some("claude-code/0.2.0"),
    );
}

#[test]
fn converts_chat_response_to_responses_response() {
    let chat = json!({
        "id": "chatcmpl_1",
        "created": 123,
        "model": "glm-5.1",
        "choices": [{
            "message": {
                "role": "assistant",
                "reasoning_content": "hidden reasoning",
                "content": "I will inspect files.",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {
                        "name": "list_files",
                        "arguments": "{\"path\":\".\"}"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {
            "prompt_tokens": 12,
            "prompt_tokens_details": {
                "cached_tokens": 8
            },
            "completion_tokens": 3,
            "completion_tokens_details": {
                "reasoning_tokens": 2
            },
            "total_tokens": 15
        }
    });

    let response = chat_response_to_responses_response(chat, "test-session").unwrap();

    assert_eq!(response["id"], "chatcmpl_1");
    assert_eq!(response["output"][0]["type"], "message");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "I will inspect files."
    );
    assert_eq!(
        response["output"][0]["reasoning_content"],
        "hidden reasoning"
    );
    assert_eq!(response["output"][1]["type"], "function_call");
    assert_eq!(response["output"][1]["call_id"], "call_1");
    assert_eq!(response["output"][1]["name"], "list_files");
    // 12 total prompt tokens already include the 8 cache-hit tokens.
    assert_eq!(response["usage"]["input_tokens"], 12);
    assert_eq!(
        response["usage"]["input_tokens_details"]["cached_tokens"],
        8
    );
    assert_eq!(response["usage"]["output_tokens"], 3);
    assert_eq!(
        response["usage"]["output_tokens_details"]["reasoning_tokens"],
        2
    );
    assert_eq!(response["usage"]["total_tokens"], 15);
}

#[test]
fn converts_apply_patch_chat_function_call_to_custom_tool_call() {
    let patch = "*** Begin Patch\n*** Add File: probe.txt\n+ok\n*** End Patch";
    let chat = json!({
        "id": "chatcmpl_1",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_patch",
                    "type": "function",
                    "function": {
                        "name": "apply_patch",
                        "arguments": serde_json::to_string(&json!({ "patch": patch })).unwrap()
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let response = chat_response_to_responses_response(chat, "test-session").unwrap();

    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["call_id"], "call_patch");
    assert_eq!(response["output"][0]["name"], "apply_patch");
    assert_eq!(response["output"][0]["input"], patch);
}

#[test]
fn converts_flat_chat_mcp_tool_call_to_namespaced_responses_item() {
    let chat = json!({
        "id": "chatcmpl_web",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_web",
                    "type": "function",
                    "function": {
                        "name": "mcp__kodex_web_tools__web_search",
                        "arguments": "{\"query\":\"latest rust\"}"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let response = chat_response_to_responses_response(chat, "test-session").unwrap();

    assert_eq!(response["output"][0]["type"], "function_call");
    assert_eq!(response["output"][0]["call_id"], "call_web");
    assert_eq!(response["output"][0]["namespace"], "mcp__kodex_web_tools");
    assert_eq!(response["output"][0]["name"], "web_search");
    assert_eq!(
        response["output"][0]["arguments"],
        "{\"query\":\"latest rust\"}"
    );
}

#[test]
fn converts_chat_payload_to_kimi_anthropic_messages() {
    let chat = json!({
        "model": "kimi-for-coding",
        "stream": true,
        "max_tokens": 4096,
        "temperature": 0.2,
        "messages": [
            { "role": "system", "content": "base" },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": "hello" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,aW1n" } }
                ]
            },
            {
                "role": "assistant",
                "content": "checking",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "read_file", "arguments": "{\"path\":\"main.rs\"}" }
                }]
            },
            { "role": "tool", "tool_call_id": "call_1", "content": "file body" }
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read file",
                "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
            }
        }]
    });

    let anthropic = chat_payload_to_anthropic_payload(chat, false);

    assert_eq!(anthropic["model"], "kimi-for-coding");
    assert_eq!(anthropic["max_tokens"], 4096);
    assert_eq!(anthropic["system"], "base");
    assert_eq!(anthropic["messages"][0]["role"], "user");
    assert_eq!(anthropic["messages"][0]["content"][0]["text"], "hello");
    assert_eq!(anthropic["messages"][0]["content"][1]["type"], "image");
    assert_eq!(
        anthropic["messages"][0]["content"][1]["source"]["type"],
        "base64"
    );
    assert_eq!(
        anthropic["messages"][0]["content"][1]["source"]["media_type"],
        "image/png"
    );
    assert_eq!(
        anthropic["messages"][0]["content"][1]["source"]["data"],
        "aW1n"
    );
    assert_eq!(anthropic["messages"][1]["role"], "assistant");
    assert_eq!(anthropic["messages"][1]["content"][0]["text"], "checking");
    assert_eq!(anthropic["messages"][1]["content"][1]["type"], "tool_use");
    assert_eq!(anthropic["messages"][1]["content"][1]["name"], "read_file");
    assert_eq!(
        anthropic["messages"][1]["content"][1]["input"]["path"],
        "main.rs"
    );
    assert_eq!(anthropic["messages"][2]["role"], "user");
    assert_eq!(
        anthropic["messages"][2]["content"][0]["type"],
        "tool_result"
    );
    assert_eq!(
        anthropic["messages"][2]["content"][0]["tool_use_id"],
        "call_1"
    );
    assert_eq!(anthropic["tools"][0]["name"], "read_file");
    assert_eq!(
        anthropic["tools"][0]["input_schema"]["properties"]["path"]["type"],
        "string"
    );
    assert!(anthropic.get("stream").is_none());
}

#[test]
fn chat_to_anthropic_preserves_tool_choice_strings() {
    // Regression: chat_payload_to_anthropic_payload used to drop `tool_choice`
    // entirely, so providers that rely on it (e.g. forcing tool use in long
    // agentic turns) lost the hint and could prematurely end_turn.
    let chat = json!({
        "model": "minimax-m3",
        "messages": [{ "role": "user", "content": "go" }],
        "tools": [{
            "type": "function",
            "function": { "name": "read_file", "parameters": { "type": "object" } }
        }],
        "tool_choice": "required"
    });

    let anthropic = chat_payload_to_anthropic_payload(chat, false);

    assert_eq!(anthropic["tool_choice"]["type"], "any");
}

#[test]
fn chat_to_anthropic_preserves_tool_choice_function_object() {
    let chat = json!({
        "model": "minimax-m3",
        "messages": [{ "role": "user", "content": "go" }],
        "tools": [{
            "type": "function",
            "function": { "name": "read_file", "parameters": { "type": "object" } }
        }],
        "tool_choice": { "type": "function", "function": { "name": "read_file" } }
    });

    let anthropic = chat_payload_to_anthropic_payload(chat, false);

    assert_eq!(anthropic["tool_choice"]["type"], "tool");
    assert_eq!(anthropic["tool_choice"]["name"], "read_file");
}

#[test]
fn chat_to_anthropic_auto_tool_choice_maps_to_auto() {
    let chat = json!({
        "model": "minimax-m3",
        "messages": [{ "role": "user", "content": "go" }],
        "tool_choice": "auto"
    });

    let anthropic = chat_payload_to_anthropic_payload(chat, false);

    assert_eq!(anthropic["tool_choice"]["type"], "auto");
}

#[test]
fn converts_anthropic_tools_to_chat_completion_tools() {
    let anthropic = json!({
        "model": "deepseek-v4-pro",
        "stream": true,
        "max_tokens": 4096,
        "messages": [
            { "role": "user", "content": [{ "type": "text", "text": "inspect" }] }
        ],
        "tools": [{
            "name": "Read",
            "description": "Read a file",
            "input_schema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string" }
                },
                "required": ["file_path"]
            }
        }],
        "tool_choice": { "type": "auto" }
    });

    let chat = anthropic_payload_to_chat_payload(anthropic, "test-session");

    assert_eq!(chat["model"], "deepseek-v4-pro");
    assert_eq!(chat["stream"], true);
    assert_eq!(chat["messages"][0]["role"], "user");
    assert_eq!(chat["messages"][0]["content"], "inspect");
    assert_eq!(chat["tools"][0]["type"], "function");
    assert_eq!(chat["tools"][0]["function"]["name"], "Read");
    assert_eq!(
        chat["tools"][0]["function"]["parameters"]["properties"]["file_path"]["type"],
        "string"
    );
    assert_eq!(chat["tool_choice"], "auto");
}

#[test]
fn converts_anthropic_image_blocks_to_chat_image_content() {
    let anthropic = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": "inspect" },
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": "image/jpeg",
                        "data": "anBn"
                    }
                }
            ]
        }]
    });

    let chat = anthropic_payload_to_chat_payload(anthropic, "test-session");

    assert_eq!(chat["messages"][0]["role"], "user");
    assert_eq!(chat["messages"][0]["content"][0]["type"], "text");
    assert_eq!(chat["messages"][0]["content"][0]["text"], "inspect");
    assert_eq!(chat["messages"][0]["content"][1]["type"], "image_url");
    assert_eq!(
        chat["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/jpeg;base64,anBn"
    );
}

#[test]
fn converts_anthropic_tool_history_to_chat_completion_messages() {
    let anthropic = json!({
        "model": "deepseek-v4-pro",
        "messages": [
            {
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "call_1",
                    "name": "Read",
                    "input": { "file_path": "README.md" }
                }]
            },
            {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call_1",
                    "content": "file body"
                }]
            }
        ]
    });

    let chat = anthropic_payload_to_chat_payload(anthropic, "test-session");

    assert_eq!(chat["messages"][0]["role"], "assistant");
    assert!(chat["messages"][0]["content"].is_null());
    assert_eq!(chat["messages"][0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(
        chat["messages"][0]["tool_calls"][0]["function"]["name"],
        "Read"
    );
    assert_eq!(
        chat["messages"][0]["tool_calls"][0]["function"]["arguments"],
        "{\"file_path\":\"README.md\"}"
    );
    assert_eq!(chat["messages"][1]["role"], "tool");
    assert_eq!(chat["messages"][1]["tool_call_id"], "call_1");
    assert_eq!(chat["messages"][1]["content"], "file body");
}

#[test]
fn converts_kimi_anthropic_response_to_responses_response() {
    let anthropic = json!({
        "id": "msg_1",
        "model": "kimi-for-coding",
        "content": [
            { "type": "text", "text": "I will read it." },
            {
                "type": "tool_use",
                "id": "call_1",
                "name": "read_file",
                "input": { "path": "main.rs" }
            }
        ],
        "usage": { "input_tokens": 12, "output_tokens": 5 }
    });

    let response = anthropic_response_to_responses_response(anthropic);

    assert_eq!(response["id"], "msg_1");
    assert_eq!(response["model"], "kimi-for-coding");
    assert_eq!(response["output"][0]["type"], "message");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "I will read it."
    );
    assert_eq!(response["output"][1]["type"], "function_call");
    assert_eq!(response["output"][1]["call_id"], "call_1");
    assert_eq!(response["output"][1]["name"], "read_file");
    assert_eq!(response["output"][1]["arguments"], "{\"path\":\"main.rs\"}");
    assert_eq!(response["usage"]["input_tokens"], 12);
    assert_eq!(response["usage"]["output_tokens"], 5);
    assert_eq!(response["usage"]["total_tokens"], 17);
}

#[test]
fn anthropic_non_stream_max_tokens_maps_to_responses_incomplete() {
    // Regression: a non-stream Anthropic Messages response whose top-level
    // `stop_reason` is `max_tokens` (i.e. the model was truncated and never
    // got to emit its tool_use block) used to be converted to a Responses
    // object with `status: "completed"` and no `stop_reason`/`incomplete_details`,
    // which made the downstream client believe the turn ended normally.
    let anthropic = json!({
        "id": "msg_trunc",
        "model": "minimax-m3",
        "stop_reason": "max_tokens",
        "content": [
            { "type": "text", "text": "I will now call a tool but the output was cut" }
        ],
        "usage": { "input_tokens": 10, "output_tokens": 4096 }
    });

    let response = anthropic_response_to_responses_response(anthropic);

    assert_eq!(response["status"], "incomplete");
    assert_eq!(
        response["incomplete_details"]["reason"],
        "max_output_tokens"
    );
    // The text block is still preserved so nothing is lost.
    assert_eq!(response["output"][0]["type"], "message");
}

#[test]
fn anthropic_non_stream_end_turn_maps_to_responses_completed() {
    let anthropic = json!({
        "id": "msg_ok",
        "model": "minimax-m3",
        "stop_reason": "end_turn",
        "content": [{ "type": "text", "text": "done" }],
        "usage": { "input_tokens": 1, "output_tokens": 1 }
    });

    let response = anthropic_response_to_responses_response(anthropic);

    assert_eq!(response["status"], "completed");
    assert!(
        response.get("incomplete_details").is_none() || response["incomplete_details"].is_null()
    );
}

#[test]
fn anthropic_non_stream_tool_use_maps_to_responses_completed() {
    let anthropic = json!({
        "id": "msg_tool",
        "model": "minimax-m3",
        "stop_reason": "tool_use",
        "content": [
            { "type": "text", "text": "reading" },
            { "type": "tool_use", "id": "call_1", "name": "read_file", "input": { "path": "a.rs" } }
        ],
        "usage": { "input_tokens": 1, "output_tokens": 1 }
    });

    let response = anthropic_response_to_responses_response(anthropic);

    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][1]["type"], "function_call");
}

#[test]
fn anthropic_non_stream_refusal_maps_to_responses_incomplete_content_filter() {
    let anthropic = json!({
        "id": "msg_refusal",
        "model": "minimax-m3",
        "stop_reason": "refusal",
        "content": [{ "type": "text", "text": "" }],
        "usage": { "input_tokens": 1, "output_tokens": 1 }
    });

    let response = anthropic_response_to_responses_response(anthropic);

    assert_eq!(response["status"], "incomplete");
    assert_eq!(response["incomplete_details"]["reason"], "content_filter");
}

#[test]
fn anthropic_non_stream_missing_stop_reason_stays_completed() {
    // Parity with previous behavior: an upstream that omits `stop_reason`
    // entirely is treated as a normal end_turn (completed), never incomplete.
    let anthropic = json!({
        "id": "msg_nostop",
        "model": "minimax-m3",
        "content": [{ "type": "text", "text": "hi" }],
        "usage": { "input_tokens": 1, "output_tokens": 1 }
    });

    let response = anthropic_response_to_responses_response(anthropic);

    assert_eq!(response["status"], "completed");
}

#[test]
fn wraps_non_stream_response_as_responses_sse() {
    let response = json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 123,
        "model": "deepseek-v4-pro",
        "status": "completed",
        "output": [{
            "id": "msg_proxy",
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{ "type": "output_text", "text": "done" }]
        }],
        "usage": { "input_tokens": 1, "output_tokens": 1, "total_tokens": 2 }
    });

    let sse = responses_response_to_sse(&response);
    let text = String::from_utf8(sse).unwrap();

    assert!(text.contains("event: response.output_item.added"));
    assert!(text.contains("event: response.output_text.delta"));
    assert!(text.contains("\"delta\":\"done\""));
    assert!(text.contains("event: response.completed"));
    assert!(text.contains("data: [DONE]"));
}

#[test]
fn converts_chat_stream_to_responses_stream() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"list_files\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\".\\\"}\"}}]}}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3,\"total_tokens\":15}}\n\n",
        "data: [DONE]\n\n"
    );

    let normalized = chat_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: response.output_text.delta"));
    assert!(text.contains("event: response.function_call_arguments.delta"));
    assert!(text.contains("event: response.function_call_arguments.done"));
    assert!(text.contains("event: response.completed"));
    assert!(text.contains("\"name\":\"list_files\""));
    assert!(text.contains("\"arguments\":\"{\\\"path\\\":\\\".\\\"}\""));
    assert!(text.contains("\"input_tokens\":12"));
    assert!(text.contains("data: [DONE]"));
}

/// Regression: the codex thinking block never appeared for chat-backed
/// providers.
///
/// The model's thinking arrives as `choices[].delta.reasoning_content`. The
/// converter collected it but published it only as a non-standard
/// `reasoning_content` field on the final items, which Codex does not read —
/// reasoning text reaches a Responses client exclusively through
/// `response.reasoning_summary_text.delta` (inside an open `reasoning` output
/// item; without one Codex reports "ReasoningSummaryDelta without active
/// item"). The ACP layer forwards those deltas as `agent_thought_chunk`, which
/// is what renders the thinking block.
#[test]
fn converts_chat_stream_reasoning_content_into_a_responses_reasoning_summary() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_r\",\"model\":\"deepseek-v4-pro-r1\",\"choices\":[{\"delta\":{\"reasoning_content\":\"We need 17*23\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_r\",\"choices\":[{\"delta\":{\"reasoning_content\":\" = 391.\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_r\",\"choices\":[{\"delta\":{\"content\":\"391\"}}]}\n\n",
        "data: [DONE]\n\n"
    );

    let text = String::from_utf8(chat_sse_to_responses_sse(body.as_bytes())).unwrap();

    // The reasoning item must be announced before the first summary delta.
    let item_added = text
        .find("\"type\":\"reasoning\"")
        .expect("the reasoning output item must be announced");
    let first_delta = text
        .find("event: response.reasoning_summary_text.delta")
        .expect("reasoning deltas must be forwarded");
    assert!(
        item_added < first_delta,
        "the reasoning item has to open before its deltas: {text}"
    );
    assert!(text.contains("event: response.reasoning_summary_part.added"));
    assert!(text.contains("\"summary_index\":0"));
    assert!(text.contains("\"delta\":\"We need 17*23\""));
    assert!(text.contains("\"delta\":\" = 391.\""));

    // The reasoning closes before the answer opens, and never leaks into the
    // assistant text: the stream's only output_text delta is the answer.
    let reasoning_done = text
        .find("event: response.reasoning_summary_text.done")
        .expect("the reasoning summary must be closed");
    let message_item = text
        .find("\"id\":\"msg_proxy\"")
        .expect("the assistant message item must exist");
    assert!(
        reasoning_done < message_item,
        "reasoning closes before the assistant message: {text}"
    );
    assert!(text.contains("\"text\":\"We need 17*23 = 391.\""));
    let output_text_deltas = text
        .lines()
        .filter(|line| line.starts_with("event: response.output_text.delta"))
        .count();
    assert_eq!(
        output_text_deltas, 1,
        "exactly one assistant text delta is expected: {text}"
    );
    assert!(text.contains("\"delta\":\"391\""));
}

/// A reasoning-only turn (no assistant text, no tool call) must still close its
/// summary — some reasoning models emit nothing else.
#[test]
fn chat_stream_reasoning_only_turn_closes_its_summary() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_r\",\"choices\":[{\"delta\":{\"reasoning_content\":\"only thinking\"}}]}\n\n",
        "data: [DONE]\n\n"
    );

    let text = String::from_utf8(chat_sse_to_responses_sse(body.as_bytes())).unwrap();

    assert!(text.contains("event: response.reasoning_summary_text.delta"));
    assert!(text.contains("event: response.reasoning_summary_text.done"));
    assert!(text.contains("\"text\":\"only thinking\""));
}

#[test]
fn converts_flat_chat_stream_tool_call_to_namespaced_responses_stream() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_web\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_web\",\"type\":\"function\",\"function\":{\"name\":\"mcp__kodex_web_tools__web_search\",\"arguments\":\"{\\\"query\\\":\"}}]}}]}\n\n",
        "data:{\"id\":\"chatcmpl_web\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"latest rust\\\"}\"}}]}}]}\n\n",
        "data: [DONE]\n\n"
    );

    let normalized = chat_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("\"namespace\":\"mcp__kodex_web_tools\""));
    assert!(text.contains("\"name\":\"web_search\""));
    assert!(text.contains("\"arguments\":\"{\\\"query\\\":\\\"latest rust\\\"}\""));
}

#[test]
fn converts_chat_stream_to_anthropic_stream() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"finish_reason\":\"stop\",\"delta\":{}}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3,\"total_tokens\":15}}\n\n",
        "data: [DONE]\n\n"
    );

    let normalized = chat_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: message_start"));
    assert!(text.contains("event: content_block_start"));
    assert!(text.contains("event: content_block_delta"));
    assert!(text.contains("\"type\":\"text_delta\""));
    assert!(text.contains("\"text\":\"hello\""));
    assert!(text.contains("event: content_block_stop"));
    assert!(text.contains("event: message_delta"));
    assert!(text.contains("\"stop_reason\":\"end_turn\""));
    assert!(text.contains("\"input_tokens\":12"));
    assert!(text.contains("event: message_stop"));
}

#[test]
fn preserves_markdown_newlines_in_anthropic_stream() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"content\":\"核心功能是：\\n\\n1. 第一项\\n\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"content\":\"2. 第二项\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"finish_reason\":\"stop\",\"delta\":{}}]}\n\n",
        "data: [DONE]\n\n"
    );

    let normalized = chat_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("核心功能是：\\n\\n1. 第一项\\n"));
    assert!(text.contains("2. 第二项"));
}

#[test]
fn skips_empty_chat_text_deltas_in_anthropic_stream() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"content\":\"\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"finish_reason\":\"stop\",\"delta\":{}}]}\n\n",
        "data: [DONE]\n\n"
    );

    let normalized = chat_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: message_start"));
    assert!(!text.contains("event: content_block_start"));
    assert!(!text.contains("event: content_block_delta"));
    assert!(text.contains("\"stop_reason\":\"end_turn\""));
    assert!(text.contains("event: message_stop"));
}

#[test]
fn converts_chat_tool_stream_to_anthropic_tool_use() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"list_files\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\".\\\"}\"}}]}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"finish_reason\":\"tool_calls\",\"delta\":{}}]}\n\n",
        "data: [DONE]\n\n"
    );

    let normalized = chat_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("\"type\":\"tool_use\""));
    assert!(text.contains("\"id\":\"call_1\""));
    assert!(text.contains("\"name\":\"list_files\""));
    assert!(text.contains("\"type\":\"input_json_delta\""));
    assert!(text.contains("\"partial_json\":\"{\\\"path\\\":\""));
    assert!(text.contains("\"partial_json\":\"\\\".\\\"}\""));
    assert!(text.contains("\"stop_reason\":\"tool_use\""));
}

#[test]
fn restores_deepseek_reasoning_for_anthropic_tool_history() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"reasoning_content\":\"tool thinking\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_cached_tool\",\"type\":\"function\",\"function\":{\"name\":\"Read\",\"arguments\":\"{\\\"file_path\\\":\\\"README.md\\\"}\"}}]}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"finish_reason\":\"tool_calls\",\"delta\":{}}]}\n\n",
        "data: [DONE]\n\n"
    );
    let _ = chat_sse_to_anthropic_sse(body.as_bytes());

    let anthropic = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "assistant",
            "content": [{
                "type": "tool_use",
                "id": "call_cached_tool",
                "name": "Read",
                "input": { "file_path": "README.md" }
            }]
        }]
    });

    let chat = anthropic_payload_to_chat_payload(anthropic, "test-session");

    assert_eq!(chat["messages"][0]["reasoning_content"], "tool thinking");
}

#[test]
fn converts_chat_stream_incrementally() {
    let mut converter = ChatSseStreamConverter::new("test-session");

    let first = converter.push_chunk(
            b"data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"content\":\"hel",
        );
    assert!(first.is_empty());

    let second = converter.push_chunk(b"lo\"}}]}\n\n");
    let second = String::from_utf8(second).unwrap();
    assert!(second.contains("event: response.output_text.delta"));
    assert!(second.contains("\"delta\":\"hello\""));

    let done = String::from_utf8(converter.finish()).unwrap();
    assert!(done.contains("event: response.completed"));
    assert!(done.contains("data: [DONE]"));
}

#[test]
fn preserves_deepseek_stream_reasoning_content() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"reasoning_content\":\"think \"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"reasoning_content\":\"more\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"content\":\"answer\"}}]}\n\n",
        "data: [DONE]\n\n"
    );

    let normalized = chat_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("\"model\":\"deepseek-v4-pro\""));
    assert!(text.contains("\"reasoning_content\":\"think more\""));
    assert!(text.contains("\"text\":\"answer\""));
}

#[test]
fn injects_remembered_reasoning_content_into_next_chat_request() {
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"reasoning_content\":\"cached thinking\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"content\":\"unique cached answer\"}}]}\n\n",
        "data: [DONE]\n\n"
    );
    let _ = chat_sse_to_responses_sse(body.as_bytes());
    let payload = json!({
        "input": [{
            "type": "message",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": "unique cached answer" }]
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();

    assert_eq!(chat["messages"][0]["role"], "assistant");
    assert_eq!(chat["messages"][0]["content"], "unique cached answer");
    assert_eq!(chat["messages"][0]["reasoning_content"], "cached thinking");
}

#[test]
fn reasoning_history_isolated_per_session() {
    // Session A streams a reasoning-content + content pair. The test SSE
    // helper writes into the shared "test-session" bucket.
    let body = concat!(
        "data:{\"id\":\"chatcmpl_1\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"reasoning_content\":\"session a thinking\"}}]}\n\n",
        "data:{\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"content\":\"shared answer text\"}}]}\n\n",
        "data: [DONE]\n\n"
    );
    let _ = chat_sse_to_responses_sse(body.as_bytes());

    // Session B sends the *same* assistant text under a different session
    // id. It must NOT inherit session A's reasoning_content.
    let payload = json!({
        "input": [{
            "type": "message",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": "shared answer text" }]
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "session-b").unwrap();

    assert_eq!(chat["messages"][0]["role"], "assistant");
    assert_eq!(chat["messages"][0]["content"], "shared answer text");
    assert!(
        chat["messages"][0].get("reasoning_content").is_none(),
        "session B must not see reasoning_content remembered for session A"
    );
}

#[test]
fn leaves_uncached_deepseek_text_history_without_fake_reasoning() {
    let payload = json!({
        "input": [{
            "type": "message",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": "uncached assistant answer" }]
        }]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();

    assert_eq!(chat["messages"][0]["role"], "assistant");
    assert_eq!(chat["messages"][0]["content"], "uncached assistant answer");
    assert!(chat["messages"][0].get("reasoning_content").is_none());
}

#[test]
fn normalizes_deepseek_assistant_messages_before_upstream_request() {
    let payload = json!({
        "model": "deepseek-v4-pro",
        "messages": [
            { "role": "system", "content": "base" },
            { "role": "assistant", "content": "older answer" },
            {
                "role": "assistant",
                "content": "answer with reasoning",
                "reasoning_content": "already present"
            }
        ],
        "stream": true
    });

    let normalized = normalize_chat_payload_for_provider(payload, "deepseek", "test-session");

    assert!(normalized["messages"][1].get("reasoning_content").is_none());
    assert_eq!(
        normalized["messages"][2]["reasoning_content"],
        "already present"
    );
}

#[test]
fn normalizes_timiai_deepseek_assistant_messages_before_chat_upstream_request() {
    let payload = json!({
        "model": "deepseek-v4-pro-r1",
        "messages": [
            { "role": "system", "content": "base" },
            { "role": "assistant", "content": "older answer" }
        ],
        "stream": true
    });

    let normalized = normalize_chat_payload_for_provider(payload, "timiai", "test-session");

    assert!(normalized["messages"][1].get("reasoning_content").is_none());
}

#[test]
fn disables_deepseek_thinking_when_tool_reasoning_history_is_missing() {
    let payload = json!({
        "model": "deepseek-v4-pro",
        "messages": [
            { "role": "user", "content": "inspect" },
            {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_missing_reasoning",
                    "type": "function",
                    "function": { "name": "Read", "arguments": "{\"file_path\":\"README.md\"}" }
                }]
            },
            { "role": "tool", "tool_call_id": "call_missing_reasoning", "content": "file contents" }
        ],
        "reasoning_effort": "max",
        "stream": true
    });

    let normalized = normalize_chat_payload_for_provider(payload, "deepseek", "test-session");

    assert_eq!(normalized["thinking"]["type"], "disabled");
    assert!(normalized.get("reasoning_effort").is_none());
    assert!(normalized["messages"][1].get("reasoning_content").is_none());
}

#[test]
fn rewrites_xiaomi_anthropic_display_model_to_upstream_slug() {
    let payload = json!({
        "model": "MiMo-V2.5-Pro",
        "messages": [{ "role": "user", "content": "hello" }],
        "stream": true
    });

    let normalized = normalize_native_anthropic_payload(payload, "xiaomi_mimo");

    assert_eq!(normalized["model"], "mimo-v2.5-pro");
}

#[test]
fn rewrites_xiaomi_chat_completion_display_model_to_upstream_slug() {
    let payload = json!({
        "model": "MiMo-V2.5-Pro",
        "messages": [{ "role": "user", "content": "hello" }],
        "stream": true
    });

    let normalized = normalize_chat_payload_for_provider(payload, "xiaomi_mimo", "test-session");

    assert_eq!(normalized["model"], "mimo-v2.5-pro");
}

#[test]
fn leaves_non_xiaomi_anthropic_model_names_unchanged() {
    let payload = json!({
        "model": "kimi-for-coding",
        "messages": [{ "role": "user", "content": "hello" }]
    });

    let normalized = normalize_native_anthropic_payload(payload, "kimi_code");

    assert_eq!(normalized["model"], "kimi-for-coding");
}

#[test]
fn maps_xiaomi_router_queue_limitation_to_http_429() {
    let body = br#"{
            "error": {
                "code": "429",
                "message": "Cluster rate limit exceeded, request queued but not admitted",
                "type": "router_queue_limitation"
            }
        }"#;

    let status = normalize_upstream_error_status(StatusCode::BAD_REQUEST, body);

    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[test]
fn groups_consecutive_responses_function_calls_before_outputs() {
    let payload = json!({
        "input": [
            { "role": "user", "content": "run tools" },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "list_files",
                "arguments": "{}"
            },
            {
                "type": "function_call",
                "call_id": "call_2",
                "name": "read_file",
                "arguments": "{\"path\":\"README.md\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "files"
            },
            {
                "type": "function_call_output",
                "call_id": "call_2",
                "output": "readme"
            }
        ]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();

    assert_eq!(chat["messages"][0]["role"], "user");
    assert_eq!(chat["messages"][1]["role"], "assistant");
    assert_eq!(
        chat["messages"][1]["tool_calls"].as_array().unwrap().len(),
        2
    );
    assert_eq!(chat["messages"][1]["tool_calls"][0]["id"], "call_1");
    assert_eq!(chat["messages"][1]["tool_calls"][1]["id"], "call_2");
    assert_eq!(chat["messages"][2]["role"], "tool");
    assert_eq!(chat["messages"][2]["tool_call_id"], "call_1");
    assert_eq!(chat["messages"][3]["role"], "tool");
    assert_eq!(chat["messages"][3]["tool_call_id"], "call_2");
}

#[test]
fn ignores_unsupported_responses_input_item() {
    let payload = json!({
        "input": [
            {
                "type": "unsupported",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "recovered answer" }]
            },
            {
                "role": "user",
                "content": "hello"
            }
        ]
    });

    let chat = responses_payload_to_chat_payload(payload, "deepseek", "test-session").unwrap();

    assert_eq!(chat["messages"].as_array().unwrap().len(), 2);
    assert_eq!(chat["messages"][0]["role"], "assistant");
    assert_eq!(chat["messages"][0]["content"], "recovered answer");
    assert!(chat["messages"][0].get("reasoning_content").is_none());
    assert_eq!(chat["messages"][1]["role"], "user");
    assert_eq!(chat["messages"][1]["content"], "hello");
}

// ---------------------------------------------------------------------------
// Anthropic SSE → Responses SSE streaming converter tests
// ---------------------------------------------------------------------------

#[test]
fn converts_anthropic_stream_text_to_responses_stream() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-test\",\"content\":[]}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" world\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    let normalized = anthropic_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: response.output_item.added"));
    assert!(text.contains("\"type\":\"message\""));
    assert!(text.contains("event: response.output_text.delta"));
    assert!(text.contains("\"delta\":\"hello\""));
    assert!(text.contains("\"delta\":\" world\""));
    assert!(text.contains("event: response.output_item.done"));
    assert!(text.contains("event: response.completed"));
    assert!(text.contains("\"status\":\"completed\""));
    assert!(text.contains("\"input_tokens\":10"));
    assert!(text.contains("data: [DONE]"));
}

/// True Anthropic streams put `input_tokens` (and cache fields) in
/// `message_start.message.usage` and only the final `output_tokens` in
/// `message_delta.usage`. The converter must surface the `message_start`
/// input — otherwise the context-occupancy gauge reads 0 for models served
/// through the Anthropic messages streaming endpoint — while taking
/// `output_tokens` from `message_delta`.
#[test]
fn anthropic_stream_surfaces_message_start_input_usage() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-test\",\"usage\":{\"input_tokens\":2095,\"cache_read_input_tokens\":20939,\"cache_creation_input_tokens\":0,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":503}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    let normalized = anthropic_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    // input_tokens lives only in message_start; it must surface — folded with
    // the cache prefix (true Anthropic reports input as non-cached) — instead
    // of being dropped (the old bug zeroed the gauge). 2095 + 20939 = 23034.
    assert!(text.contains("\"input_tokens\":23034"));
    assert!(text.contains("\"cached_tokens\":20939"));
    // output_tokens comes from message_delta (final), overriding the
    // message_start placeholder of 1.
    assert!(text.contains("\"output_tokens\":503"));
}

/// Non-streaming Anthropic Messages response: `input_tokens` is the
/// non-cached subset; the cache prefix must be folded in so the
/// cache-inclusive context occupancy is correct (mirrors the streaming path).
#[test]
fn anthropic_response_folds_cache_into_input_tokens() {
    let anthropic = json!({
        "id": "msg_1",
        "model": "claude-test",
        "stop_reason": "end_turn",
        "content": [{ "type": "text", "text": "hi" }],
        "usage": {
            "input_tokens": 2095,
            "cache_read_input_tokens": 20939,
            "cache_creation_input_tokens": 0,
            "output_tokens": 503
        }
    });
    let response = anthropic_response_to_responses_response(anthropic);
    assert_eq!(response["usage"]["input_tokens"], 23034);
    assert_eq!(
        response["usage"]["input_tokens_details"]["cached_tokens"],
        20939
    );
    assert_eq!(response["usage"]["output_tokens"], 503);
    assert_eq!(response["usage"]["total_tokens"], 23537);
}

#[test]
fn converts_anthropic_stream_tool_use_to_responses_function_call() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"model\":\"claude-test\",\"content\":[]}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"list_files\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\".\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    let normalized = anthropic_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: response.output_item.added"));
    assert!(text.contains("\"type\":\"function_call\""));
    assert!(text.contains("\"name\":\"list_files\""));
    assert!(text.contains("event: response.function_call_arguments.delta"));
    assert!(text.contains("\"delta\":\"{\\\"path\\\":\""));
    assert!(text.contains("event: response.function_call_arguments.done"));
    assert!(text.contains("\"arguments\":\"{\\\"path\\\":\\\".\\\"}\""));
    assert!(text.contains("event: response.output_item.done"));
    assert!(text.contains("event: response.completed"));
    assert!(text.contains("data: [DONE]"));
}

#[test]
fn converts_anthropic_stream_apply_patch_to_custom_tool_call() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_3\",\"model\":\"claude-test\",\"content\":[]}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_patch\",\"name\":\"apply_patch\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"abc\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    let normalized = anthropic_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("\"type\":\"custom_tool_call\""));
    assert!(text.contains("\"name\":\"apply_patch\""));
    assert!(text.contains("\"input\":\"abc\""));
    assert!(!text.contains("response.function_call_arguments.delta"));
}

#[test]
fn converts_anthropic_stream_incrementally_across_chunks() {
    let mut converter = AnthropicSseToResponsesConverter::new("test-session");

    let first = converter.push_chunk(
        b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"model\":\"c\"}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hel",
    );
    // The partial event at the end should not emit yet.
    assert!(
        first.is_empty()
            || !String::from_utf8(first.clone())
                .unwrap()
                .contains("\"delta\":\"hel")
    );

    let second = converter.push_chunk(b"lo\"}}\n\n");
    let second = String::from_utf8(second).unwrap();
    assert!(second.contains("event: response.output_text.delta"));
    assert!(second.contains("\"delta\":\"hello\""));

    let done = String::from_utf8(converter.finish()).unwrap();
    assert!(done.contains("event: response.completed"));
    assert!(done.contains("data: [DONE]"));
}

// ---------------------------------------------------------------------------
// Responses SSE → Anthropic SSE streaming converter tests
// ---------------------------------------------------------------------------

#[test]
fn converts_responses_stream_text_to_anthropic_stream() {
    let body = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-test\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":0,\"content_index\":0,\"item_id\":\"msg_1\",\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"item_id\":\"msg_1\",\"delta\":\"hello\"}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"item_id\":\"msg_1\",\"delta\":\" world\"}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"output_index\":0,\"content_index\":0,\"item_id\":\"msg_1\",\"text\":\"hello world\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-test\",\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":2}}}\n\n",
        "data: [DONE]\n\n",
    );

    let normalized = responses_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: message_start"));
    assert!(text.contains("\"id\":\"resp_1\""));
    assert!(text.contains("event: content_block_start"));
    assert!(text.contains("\"type\":\"text\""));
    assert!(text.contains("event: content_block_delta"));
    assert!(text.contains("\"type\":\"text_delta\""));
    assert!(text.contains("\"text\":\"hello\""));
    assert!(text.contains("\"text\":\" world\""));
    assert!(text.contains("event: content_block_stop"));
    assert!(text.contains("event: message_delta"));
    assert!(text.contains("\"stop_reason\":\"end_turn\""));
    assert!(text.contains("\"input_tokens\":10"));
    assert!(text.contains("event: message_stop"));
}

#[test]
fn converts_responses_stream_function_call_to_anthropic_tool_use() {
    let body = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_2\",\"model\":\"gpt-test\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"call_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"list_files\",\"arguments\":\"\",\"status\":\"in_progress\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"item_id\":\"call_1\",\"delta\":\"{\\\"path\\\":\"}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"item_id\":\"call_1\",\"delta\":\"\\\".\\\"}\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"call_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"list_files\",\"arguments\":\"{\\\"path\\\":\\\".\\\"}\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_2\",\"model\":\"gpt-test\",\"status\":\"completed\",\"output\":[]}}\n\n",
        "data: [DONE]\n\n",
    );

    let normalized = responses_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: message_start"));
    assert!(text.contains("event: content_block_start"));
    assert!(text.contains("\"type\":\"tool_use\""));
    assert!(text.contains("\"id\":\"call_1\""));
    assert!(text.contains("\"name\":\"list_files\""));
    assert!(text.contains("event: content_block_delta"));
    assert!(text.contains("\"type\":\"input_json_delta\""));
    assert!(text.contains("\"partial_json\":\"{\\\"path\\\":\""));
    assert!(text.contains("event: content_block_stop"));
    assert!(text.contains("event: message_delta"));
    assert!(text.contains("\"stop_reason\":\"tool_use\""));
    assert!(text.contains("event: message_stop"));
}

#[test]
fn converts_responses_stream_apply_patch_to_tool_use() {
    let body = concat!(
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"cp\",\"type\":\"custom_tool_call\",\"call_id\":\"cp\",\"name\":\"apply_patch\",\"input\":\"abc\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"cp\",\"type\":\"custom_tool_call\",\"call_id\":\"cp\",\"name\":\"apply_patch\",\"input\":\"abc\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[]}}\n\n",
        "data: [DONE]\n\n",
    );

    let normalized = responses_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("\"type\":\"tool_use\""));
    assert!(text.contains("\"name\":\"apply_patch\""));
    assert!(text.contains("event: message_delta"));
    assert!(text.contains("event: message_stop"));
}

#[test]
fn converts_responses_stream_incrementally_across_chunks() {
    let mut converter = ResponsesSseToAnthropicConverter::new("test-session");

    let first = converter.push_chunk(
        b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"model\":\"g\"}}\n\nevent: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]}}\n\nevent: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hel",
    );
    assert!(
        first.is_empty()
            || !String::from_utf8(first.clone())
                .unwrap()
                .contains("\"text\":\"hel")
    );

    let second = converter.push_chunk(b"lo\"}\n\n");
    let second = String::from_utf8(second).unwrap();
    assert!(second.contains("event: content_block_delta"));
    assert!(second.contains("\"text\":\"hello\""));

    let done = String::from_utf8(converter.finish()).unwrap();
    assert!(done.contains("event: message_delta"));
    assert!(done.contains("event: message_stop"));
}

#[test]
fn handles_empty_responses_stream_text_gracefully() {
    let body = concat!(
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_empty\",\"model\":\"gpt-test\",\"status\":\"completed\",\"output\":[]}}\n\n",
        "data: [DONE]\n\n",
    );

    let normalized = responses_sse_to_anthropic_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    assert!(text.contains("event: message_start"));
    assert!(!text.contains("event: content_block_start"));
    assert!(!text.contains("event: content_block_delta"));
    assert!(text.contains("\"stop_reason\":\"end_turn\""));
    assert!(text.contains("event: message_stop"));
}

#[test]
fn handles_empty_anthropic_stream_text_gracefully() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_empty\",\"model\":\"claude-test\",\"content\":[]}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    let normalized = anthropic_sse_to_responses_sse(body.as_bytes());
    let text = String::from_utf8(normalized).unwrap();

    // No content_block_start so no message item text; but response.completed still emitted.
    assert!(!text.contains("event: response.output_text.delta"));
    assert!(text.contains("event: response.completed"));
    assert!(text.contains("data: [DONE]"));
}

// ---------------------------------------------------------------------------
// Synthetic tool-call id uniqueness
// ---------------------------------------------------------------------------
//
// When an upstream Chat Completions provider omits the `id` field on
// streamed tool-call deltas (observed with several non-OpenAI bridges), the
// proxy must still mint ids that are unique across *responses*, not just
// within a single stream. The old fallback `call_proxy_{index}` reset to 0
// for every new response, so two consecutive single-tool-call turns both
// produced `call_proxy_0` and the downstream UI could not tell them apart.

fn chat_sse_tool_call_stream_without_ids() -> String {
    // A single-turn stream that emits one tool call with NO `id` field.
    concat!(
        "data:{\"id\":\"chatcmpl_a\",\"model\":\"glm-5.2-ioa\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"list_files\",\"arguments\":\"{\\\"path\\\":\\\".\\\"}\"}}]}}]}\n\n",
        "data: [DONE]\n\n"
    ).to_string()
}

#[test]
fn synthetic_tool_call_ids_are_unique_across_streams() {
    let body = chat_sse_tool_call_stream_without_ids();

    // Two independent responses (two fresh converters) — previously both
    // would have produced `call_proxy_0`.
    let first = String::from_utf8(chat_sse_to_responses_sse(body.as_bytes())).unwrap();
    let second = String::from_utf8(chat_sse_to_responses_sse(body.as_bytes())).unwrap();

    let first_id = synthetic_tool_call_id_from_responses_sse(&first);
    let second_id = synthetic_tool_call_id_from_responses_sse(&second);

    // Each stream must still produce a synthetic id (not empty, not a bare
    // unindexed `call_proxy`).
    assert!(
        first_id.starts_with("call_proxy_"),
        "expected a numbered synthetic id, got {first_id:?}"
    );
    assert!(
        second_id.starts_with("call_proxy_"),
        "expected a numbered synthetic id, got {second_id:?}"
    );

    // The whole point: they must NOT collide.
    assert_ne!(
        first_id, second_id,
        "synthetic tool-call ids collided across streams: {first_id}"
    );
}

/// Extract the synthetic `call_id` from a responses SSE stream produced by
/// `chat_sse_to_responses_sse`. Returns the first `call_proxy_*` value found
/// in a `function_call` / `custom_tool_call` output item.
fn synthetic_tool_call_id_from_responses_sse(text: &str) -> String {
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(data.trim()) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) == Some("response.output_item.added")
            && let Some(item) = value.get("item")
        {
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            if item_type == "function_call" || item_type == "custom_tool_call" {
                if let Some(call_id) = item.get("call_id").and_then(Value::as_str) {
                    if call_id.starts_with("call_proxy_") {
                        return call_id.to_string();
                    }
                }
            }
        }
    }
    String::new()
}

// ── Upstream retry helper tests ──────────────────────────────────────────────

#[test]
fn retryable_status_covers_transient_5xx_and_429() {
    // 429 + the full transient 5xx family are retried.
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::TOO_MANY_REQUESTS
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::BAD_GATEWAY
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::GATEWAY_TIMEOUT
    ));
    // Cloudflare origin/timeout codes (520-524) are retried so a flaky CDN
    // cannot terminate the request after a single logged attempt.
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::from_u16(520).unwrap()
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::from_u16(521).unwrap()
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::from_u16(522).unwrap()
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::from_u16(523).unwrap()
    ));
    assert!(is_retryable_upstream_status(
        reqwest::StatusCode::from_u16(524).unwrap()
    ));
    // Permanent 5xx and success/4xx (except 429) are NOT retried.
    assert!(!is_retryable_upstream_status(
        reqwest::StatusCode::NOT_IMPLEMENTED
    ));
    assert!(!is_retryable_upstream_status(
        reqwest::StatusCode::BAD_REQUEST
    ));
    assert!(!is_retryable_upstream_status(
        reqwest::StatusCode::UNAUTHORIZED
    ));
    assert!(!is_retryable_upstream_status(reqwest::StatusCode::OK));
}

#[test]
fn retry_reason_maps_status_codes() {
    assert_eq!(
        retry_reason_for_status(reqwest::StatusCode::TOO_MANY_REQUESTS),
        "rate_limited"
    );
    assert_eq!(
        retry_reason_for_status(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
        "internal_server_error"
    );
    assert_eq!(
        retry_reason_for_status(reqwest::StatusCode::BAD_GATEWAY),
        "bad_gateway"
    );
    assert_eq!(
        retry_reason_for_status(reqwest::StatusCode::SERVICE_UNAVAILABLE),
        "service_unavailable"
    );
    assert_eq!(
        retry_reason_for_status(reqwest::StatusCode::GATEWAY_TIMEOUT),
        "gateway_timeout"
    );
}

#[test]
fn parses_retry_after_integer_seconds() {
    let mut headers = reqwest::header::HeaderMap::new();
    assert!(parse_retry_after_seconds(&headers).is_none());
    headers.insert(reqwest::header::RETRY_AFTER, "5".parse().unwrap());
    assert_eq!(parse_retry_after_seconds(&headers), Some(5));
    // Non-integer (HTTP date) values are ignored.
    headers.insert(
        reqwest::header::RETRY_AFTER,
        "Wed, 21 Oct 2026 07:28:00 GMT".parse().unwrap(),
    );
    assert_eq!(parse_retry_after_seconds(&headers), None);
}

#[test]
fn backoff_grows_exponentially_then_caps() {
    // Exponential schedule: 500, 1000, 2000, 4000, 8000 (capped).
    assert!(retry_backoff_duration(1, None) >= std::time::Duration::from_millis(500));
    assert!(retry_backoff_duration(1, None) < std::time::Duration::from_millis(750));
    assert!(retry_backoff_duration(2, None) >= std::time::Duration::from_millis(1000));
    assert!(retry_backoff_duration(3, None) >= std::time::Duration::from_millis(2000));
    assert!(retry_backoff_duration(4, None) >= std::time::Duration::from_millis(4000));
    // Capped at 8s even for large attempt counts.
    assert!(retry_backoff_duration(5, None) <= std::time::Duration::from_millis(8250));
    assert!(retry_backoff_duration(10, None) <= std::time::Duration::from_millis(8250));
    // Retry-After overrides the schedule, capped at 8s.
    assert_eq!(
        retry_backoff_duration(2, Some(3)),
        std::time::Duration::from_millis(3000)
    );
    assert_eq!(
        retry_backoff_duration(2, Some(30)),
        std::time::Duration::from_millis(8000)
    );
}

#[test]
fn retry_registry_round_trip_is_scoped_to_session() {
    let session = format!("retry_test_{}", uuid::Uuid::new_v4());
    // Empty attempt id is a no-op (registry is keyed by attempt id now; the
    // ACP session id is stored inside the entry).
    set_proxy_retry_status(
        "",
        &session,
        ProxyRetryStatus {
            attempt: 1,
            max_attempts: MAX_UPSTREAM_RETRIES,
            status_code: Some(429),
            reason: "rate_limited".to_string(),
            active: true,
            provider: Some("deepseek".to_string()),
        },
    );
    assert!(current_proxy_retry_status("").is_none());

    assert!(current_proxy_retry_status(&session).is_none());
    let attempt_id = format!("attempt_{}", uuid::Uuid::new_v4());
    set_proxy_retry_status(
        &attempt_id,
        &session,
        ProxyRetryStatus {
            attempt: 3,
            max_attempts: MAX_UPSTREAM_RETRIES,
            status_code: Some(502),
            reason: "bad_gateway".to_string(),
            active: true,
            provider: Some("kimi_code".to_string()),
        },
    );
    let status = current_proxy_retry_status(&session).expect("retry status recorded");
    assert_eq!(status.attempt, 3);
    assert_eq!(status.max_attempts, MAX_UPSTREAM_RETRIES);
    assert_eq!(status.status_code, Some(502));
    assert_eq!(status.reason, "bad_gateway");
    assert!(status.active);
    assert_eq!(status.provider.as_deref(), Some("kimi_code"));

    clear_proxy_retry_status_by_key(&attempt_id);
    assert!(current_proxy_retry_status(&session).is_none());
    // Clearing an absent key is a no-op.
    clear_proxy_retry_status_by_key(&attempt_id);
}

#[test]
fn any_active_proxy_retry_status_returns_most_recent_active() {
    let session_a = format!("any_a_{}", uuid::Uuid::new_v4());
    let session_b = format!("any_b_{}", uuid::Uuid::new_v4());

    // No entries → None.
    assert!(any_active_proxy_retry_status().is_none());

    let attempt_a = format!("attempt_a_{}", uuid::Uuid::new_v4());
    set_proxy_retry_status(
        &attempt_a,
        &session_a,
        ProxyRetryStatus {
            attempt: 1,
            max_attempts: MAX_UPSTREAM_RETRIES,
            status_code: Some(502),
            reason: "bad_gateway".to_string(),
            active: true,
            provider: Some("timiai".to_string()),
        },
    );
    // session_a is the only active one.
    assert_eq!(any_active_proxy_retry_status().map(|s| s.attempt), Some(1));

    let attempt_b = format!("attempt_b_{}", uuid::Uuid::new_v4());
    set_proxy_retry_status(
        &attempt_b,
        &session_b,
        ProxyRetryStatus {
            attempt: 4,
            max_attempts: MAX_UPSTREAM_RETRIES,
            status_code: Some(503),
            reason: "service_unavailable".to_string(),
            active: true,
            provider: Some("deepseek".to_string()),
        },
    );
    // session_b was updated last → it wins.
    assert_eq!(any_active_proxy_retry_status().map(|s| s.attempt), Some(4));

    clear_proxy_retry_status_by_key(&attempt_a);
    clear_proxy_retry_status_by_key(&attempt_b);
    assert!(any_active_proxy_retry_status().is_none());
}

// ── End-to-end retry integration tests (tiny mock HTTP server) ───────────────

/// Spawns a blocking mock HTTP server that replies with the given status
/// sequence (one status per inbound request) and reports how many requests it
/// actually received. `Connection: close` is sent on non-2xx so reqwest opens
/// a fresh connection for each retry attempt (avoiding keep-alive reuse
/// hiding the retry from the accept loop).
fn mock_upstream_server(
    statuses: Vec<u16>,
) -> (
    u16,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter_for_thread = counter.clone();
    let handle = std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            // Drain request line + headers + (small) body in one read.
            let mut buf = [0u8; 8192];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let idx = counter_for_thread.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let status = statuses.get(idx).copied().unwrap_or(200);
            let resp = if status == 200 {
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}"
                    .to_string()
            } else {
                // Serve any scripted error status verbatim (502, 429, 503,
                // Cloudflare 524, ...) so retry behaviour across mixed
                // transient 5xx can be exercised. Only 429 carries Retry-After.
                let extra = if status == 429 {
                    "Retry-After: 0\r\n"
                } else {
                    ""
                };
                format!(
                    "HTTP/1.1 {status} Error\r\nContent-Length: 0\r\nConnection: close\r\n{extra}\r\n"
                )
            };
            let _ = std::io::Write::write_all(&mut stream, resp.as_bytes());
            // Stop once we've answered every scripted status.
            if idx + 1 >= statuses.len() {
                break;
            }
        }
    });
    (port, counter, handle)
}

#[test]
fn send_upstream_with_retry_recovers_after_one_transient_502() {
    // First attempt → 502, second attempt → 200. Proves the retry fires.
    let (port, counter, handle) = mock_upstream_server(vec![502, 200]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let session = format!("retry_recover_{}", uuid::Uuid::new_v4());
    let response = rt
        .block_on(async {
            let client = reqwest::Client::new();
            send_upstream_with_retry(
                Some(&session),
                "test_provider",
                client
                    .post(format!("http://127.0.0.1:{port}/test"))
                    .header("Content-Type", "application/json")
                    .body(br#"{"q":1}"#.to_vec()),
            )
            .await
        })
        .expect("retry should recover with 200");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    // The server must have seen TWO requests (initial + 1 retry).
    assert_eq!(
        counter.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "expected 1 retry (2 total requests)"
    );
    // After success, the registry entry for this session is cleared.
    assert!(current_proxy_retry_status(&session).is_none());
    let _ = handle.join();
}

#[test]
fn native_responses_request_retries_transient_502() {
    // Exercises the real DeepSeek native-/responses path (not just the retry
    // helper): a transient upstream 502 must be retried once and recover.
    let (port, counter, handle) = mock_upstream_server(vec![502, 200]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let payload = json!({
        "model": "deepseek-v4-pro",
        "input": "hi",
        "stream": false
    });
    // Unique ACP session id: the retry registry is process-global and tests
    // run in parallel, so a fixed id would collide with other tests' entries.
    let acp_session = format!("acp-sid-responses-{}", uuid::Uuid::new_v4());
    let response = rt
        .block_on(async {
            proxy_native_responses_request(
                payload,
                "test-key",
                "deepseek",
                &format!("http://127.0.0.1:{port}/responses"),
                Some(&acp_session),
            )
            .await
        })
        .expect("request should recover with 200");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(
        counter.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "expected 1 retry (2 total requests)"
    );
    let _ = handle.join();
}

#[test]
fn send_upstream_with_retry_exhausts_on_persistent_502_and_clears_status() {
    // Every attempt → 502. Should retry up to MAX_UPSTREAM_RETRIES then return
    // the 502. Total upstream contacts = 1 + MAX_UPSTREAM_RETRIES. The mock
    // scripts EXACTLY that many responses so its accept loop exits instead of
    // blocking on a 7th connection that never arrives (which would hang
    // `handle.join()`).
    let total = (1 + MAX_UPSTREAM_RETRIES) as usize;
    let (port, counter, handle) = mock_upstream_server(vec![502; total]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let session = format!("retry_exhaust_{}", uuid::Uuid::new_v4());
    let response = rt
        .block_on(async {
            let client = reqwest::Client::new();
            send_upstream_with_retry(
                Some(&session),
                "test_provider",
                client
                    .post(format!("http://127.0.0.1:{port}/test"))
                    .header("Content-Type", "application/json")
                    .body(br#"{"q":1}"#.to_vec()),
            )
            .await
        })
        .expect("exhausted retries still return the final response");
    assert_eq!(response.status(), reqwest::StatusCode::BAD_GATEWAY);
    assert_eq!(
        counter.load(std::sync::atomic::Ordering::SeqCst),
        total,
        "expected exactly 1 + MAX_UPSTREAM_RETRIES upstream contacts"
    );
    // After exhaustion, the registry entry is cleared.
    assert!(current_proxy_retry_status(&session).is_none());
    let _ = handle.join();
}

#[test]
fn send_upstream_with_retry_continues_across_mixed_transient_5xx() {
    // Regression for the reported "terminated after attempt 1/5" symptom:
    // attempt 1 returns 502 (retried), attempt 2 returns a *different*
    // transient 5xx (here a Cloudflare 524) that must also be retried, then
    // 503, then 200. With a narrow allow-list the loop would bail out after
    // the first logged attempt; the expanded transient set keeps retrying.
    let (port, counter, handle) = mock_upstream_server(vec![502, 524, 503, 200]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let session = format!("retry_mixed_{}", uuid::Uuid::new_v4());
    let response = rt
        .block_on(async {
            let client = reqwest::Client::new();
            send_upstream_with_retry(
                Some(&session),
                "test_provider",
                client
                    .post(format!("http://127.0.0.1:{port}/test"))
                    .header("Content-Type", "application/json")
                    .body(br#"{"q":1}"#.to_vec()),
            )
            .await
        })
        .expect("mixed transient 5xx should eventually recover with 200");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(
        counter.load(std::sync::atomic::Ordering::SeqCst),
        4,
        "expected 3 retries then success (4 total requests)"
    );
    assert!(current_proxy_retry_status(&session).is_none());
    let _ = handle.join();
}

#[test]
fn native_anthropic_messages_retry_keys_under_acp_session_id() {
    // The /messages (Anthropic) path must key the retry registry under the ACP
    // session id (what app-core's per-session UI lookup uses), NOT the
    // provider-scoped session id that still feeds upstream headers/reasoning.
    // Without this, a retrying /messages request could never surface on the
    // active conversation's UI.
    let (port, counter, handle) = mock_upstream_server(vec![502, 502, 200]);
    let url = format!("http://127.0.0.1:{port}/v1/messages");
    let payload = json!({
        "model": "claude-3",
        "stream": false,
        "max_tokens": 16,
        "messages": [{ "role": "user", "content": "hi" }],
    });
    // Unique ACP session id: the retry registry is process-global and tests
    // run in parallel, so a fixed id would collide with other tests' entries.
    // The property under test only requires that registration and lookup use
    // the SAME ACP id (and that the provider-scoped id stays unused).
    let acp_session = format!("acp-sid-anthropic-{}", uuid::Uuid::new_v4());
    let thread_acp_session = acp_session.clone();
    let (tx, rx) = std::sync::mpsc::channel::<(bool, u16)>();
    let request_thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = rt.block_on(async {
            proxy_native_anthropic_messages_request_with_url(
                payload,
                "test-key",
                "test_native",
                "provider-scoped-sid",
                &url,
                Some(&thread_acp_session),
            )
            .await
        });
        let (ok, code) = match result {
            Ok(resp) => (true, resp.status().as_u16()),
            Err(_) => (false, 0),
        };
        let _ = tx.send((ok, code));
    });

    // While retries are in flight (502 -> 502 -> 200), the process-global
    // registry must hold the entry under the ACP id, never the provider id.
    let mut observed = None;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        if let Some(status) = current_proxy_retry_status(&acp_session) {
            observed = Some(status);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let status = observed.expect("acp-sid retry entry should appear during the 502 retries");
    assert!(
        matches!(status.attempt, 1 | 2),
        "attempt in retry range, got {}",
        status.attempt
    );
    assert_eq!(status.status_code, Some(502));
    assert_eq!(status.provider.as_deref(), Some("test_native"));
    assert!(current_proxy_retry_status("provider-scoped-sid").is_none());

    let (ok, code) = rx.recv().expect("request thread should finish");
    assert!(ok, "request should recover with 200 after retries");
    assert_eq!(code, 200);
    assert_eq!(
        counter.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "expected 2 retries then success (3 total requests)"
    );
    assert!(current_proxy_retry_status(&acp_session).is_none());
    let _ = request_thread.join();
    let _ = handle.join();
}

#[test]
fn send_upstream_with_retry_cancellation_clears_registry_entry() {
    // Regression for the "每次都是正常结束了说异常尝试" leak: when the retry
    // future is dropped while suspended in a backoff `sleep` (codex-acp
    // cancellation / session switch), the RAII `RetryGuard` must remove its
    // registry entry on drop. Previously the manual `clear` calls only ran on
    // explicit return paths, so a dropped retry left an `active:true`
    // `transport_error`/`bad_gateway` entry that the UI rendered forever.
    // The mock replies with a single persistent 502 and then exits its accept
    // loop (1 scripted status → server thread joins). The call would retry on
    // that 502; we arm a short timeout that drops the future mid-backoff and
    // then assert the registry is empty for that session.
    let (port, _counter, handle) = mock_upstream_server(vec![502]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let session = format!("retry_cancel_{}", uuid::Uuid::new_v4());
    let result = rt.block_on(async {
        let client = reqwest::Client::new();
        let fut = send_upstream_with_retry(
            Some(&session),
            "test_provider",
            client
                .post(format!("http://127.0.0.1:{port}/test"))
                .header("Content-Type", "application/json")
                .body(br#"{"q":1}"#.to_vec()),
        );
        // Drop the future after the first 502 has been received and the guard
        // has armed — well before the exponential backoff (>=500ms) elapses.
        let outcome = tokio::time::timeout(std::time::Duration::from_millis(100), fut).await;
        // Timeout fired (Err), meaning the future was dropped mid-backoff.
        assert!(outcome.is_err(), "future should be dropped mid-backoff");
    });
    let _ = result;
    // After the dropped future's `RetryGuard::drop` ran, no active entry must
    // remain for this session — the old bug would leave one here forever.
    assert!(
        current_proxy_retry_status(&session).is_none(),
        "dropped retry must not leak an active registry entry"
    );
    let _ = handle.join();
}

#[test]
fn normalize_max_tokens_renames_max_completion_tokens_to_max_tokens() {
    let payload = json!({
        "model": "glm-5.2",
        "messages": [{"role": "user", "content": "hi"}],
        "max_completion_tokens": 4096,
    });
    let out = normalize_max_tokens_for_chat_payload(payload, "timiai");
    assert_eq!(out["max_tokens"], json!(4096));
    assert!(out.get("max_completion_tokens").is_none());
}

#[test]
fn normalize_max_tokens_keeps_existing_max_tokens_and_drops_duplicate() {
    // When both fields are present, `max_tokens` wins and the redundant
    // `max_completion_tokens` is removed so the upstream never sees a
    // duplicate-parameter error.
    let payload = json!({
        "model": "glm-5.2",
        "messages": [],
        "max_completion_tokens": 8192,
        "max_tokens": 1024,
    });
    let out = normalize_max_tokens_for_chat_payload(payload, "timiai");
    assert_eq!(out["max_tokens"], json!(1024));
    assert!(out.get("max_completion_tokens").is_none());
}

#[test]
fn normalize_max_tokens_is_noop_without_max_completion_tokens() {
    let payload = json!({"model": "glm-5.2", "messages": [], "max_tokens": 512});
    let out = normalize_max_tokens_for_chat_payload(payload, "timiai");
    assert_eq!(out["max_tokens"], json!(512));
    assert!(out.get("max_completion_tokens").is_none());
}

#[test]
fn missing_upstream_usage_normalizes_to_a_valid_zero_completion_shape() {
    for usage in [
        normalized_chat_usage(None),
        normalized_chat_usage(Some(&json!({"prompt_tokens": 0, "completion_tokens": 0}))),
        normalized_anthropic_usage(None),
        normalized_anthropic_usage(Some(&json!({"input_tokens": 0, "output_tokens": 0}))),
    ] {
        assert_eq!(usage["input_tokens"], json!(0));
        assert_eq!(usage["output_tokens"], json!(0));
        assert_eq!(usage["total_tokens"], json!(0));
        assert!(usage.get("input_tokens_details").is_some());
        assert!(usage.get("output_tokens_details").is_some());
    }
}
