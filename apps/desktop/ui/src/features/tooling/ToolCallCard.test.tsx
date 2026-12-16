import { describe, it, expect, vi } from "vitest";
import { fireEvent, render } from "@testing-library/react";
import { ToolCallCard, previewToCompactPatch } from "./ToolCallCard";
import type { ToolInvocation, ToolStatus } from "../../types/index";

function makeTool(overrides: Partial<ToolInvocation> = {}): ToolInvocation {
  return {
    id: "t-1",
    call_id: "call-1",
    parent_call_id: null,
    name: "Read",
    kind: "read",
    summary: "Read file",
    status: "Succeeded",
    is_subagent: false,
    detail_text: "",
    logs: [],
    diff_paths: [],
    diff_previews: [],
    raw_input: null,
    raw_output: null,
    terminal_output: null,
    error: null,
    permission_options: [],
    permission_input: null,
    permission_decision: null,
    can_stop: false,
    stop_kind: null,
    stop_status: null,
    ...overrides,
  };
}

describe("ToolCallCard animation states", () => {
  const runningStatuses: ToolStatus[] = ["Pending", "Running"];
  const abnormalStatuses: ToolStatus[] = ["Failed", "Interrupted"];

  runningStatuses.forEach((status) => {
    it(`uses tc-bullet-active for ${status} tool`, () => {
      const tool = makeTool({ status });
      const { container } = render(
        <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
      );
      const bullet = container.querySelector(".tc-bullet");
      expect(bullet!.classList.contains("tc-bullet-active")).toBe(true);
    });
  });

  abnormalStatuses.forEach((status) => {
    it(`keeps a non-active marker for ${status} tool`, () => {
      const tool = makeTool({ status });
      const { container } = render(
        <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
      );
      const bullet = container.querySelector(".tc-bullet");
      expect(bullet).not.toBeNull();
      expect(bullet!.classList.contains("tc-bullet-active")).toBe(false);
    });
  });

  it("draws no bullet for a succeeded tool", () => {
    // The verb already says 已探索 / 已运行 / 已编辑, so a neutral dot in front
    // of every finished row was pure noise.
    const tool = makeTool({ status: "Succeeded" });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    expect(container.querySelector(".tc-bullet")).toBeNull();
    expect(container.querySelector(".tc-verb")!.textContent).toBe("已探索");
  });

  it("shows editing verb for edit tools with diff_paths", () => {
    const tool = makeTool({
      status: "Running",
      kind: "edit",
      name: "Edit",
      diff_paths: ["/test/foo.rs"],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    const verb = container.querySelector(".tc-verb");
    expect(verb!.textContent).toBe("编辑中");
  });

  it("shows explored verb for read tools without diffs", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "read",
      name: "Read",
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    const verb = container.querySelector(".tc-verb");
    expect(verb!.textContent).toBe("已探索");
  });

  it("shows exploring verb for explore subagent tasks", () => {
    const tool = makeTool({
      status: "Running",
      kind: "explore",
      name: "task",
      is_subagent: true,
      raw_input: '{"description":"探索项目结构和状态","subagent_type":"explore"}',
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    const verb = container.querySelector(".tc-verb");
    expect(verb!.textContent).toBe("探索中");
  });

  it("shows todo write tools as task plan updates instead of edits", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "tool",
      name: "todo: todo write",
      summary: "Updated (107 chars)",
      raw_input: JSON.stringify({
        content: "- [ ] 查看当前 ci.yml 文件内容\n- [x] 添加 release 分支判断逻辑",
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("任务计划");
  });

  it("shows completed AskUserQuestion tools as asked with the selected answer", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "AskUserQuestion",
      name: "AskUserQuestion",
      summary: "Permission selected: AI/ML",
      permission_decision: "Permission selected: AI/ML",
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已提问");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("AI/ML");
  });

  it("uses a neutral AskUserQuestion title instead of long answer output", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "AskUserQuestion",
      name: "AskUserQuestion",
      summary:
        'User has answered your questions: "你平时更喜欢用哪种编程语言进行开发？"="Rust". You can now continue with the user\'s answers in mind.',
      raw_input: JSON.stringify({
        questions: [{ question: "你平时更喜欢用哪种编程语言进行开发？" }],
        answers: { "你平时更喜欢用哪种编程语言进行开发？": "Rust" },
      }),
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已提问");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("提问");
  });

  it("shows running permission input tools as asking", () => {
    const tool = makeTool({
      status: "Running",
      kind: "permission",
      name: "Permission request",
      summary: "等待权限 | AI/ML",
      permission_input: {
        questions: [
          {
            id: "project_type",
            header: "项目类型",
            question: "你现在主要在做什么类型的项目？",
            is_other: false,
            is_secret: false,
            multi_select: false,
            options: [
              { label: "AI/ML", description: "机器学习、LLM 集成等" },
            ],
          },
        ],
      },
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("提问中");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("提问");
  });

  it("does not show CodeBuddy skill tools as edits without edit payloads", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      summary: "d:/work/ArtAssets/.codebuddy/skills/openspec-propose",
      raw_input: JSON.stringify({
        skill: "openspec-propose",
        args: "Create OpenSpec artifacts",
      }),
      raw_output:
        "Base directory for this skill: d:\\work\\ArtAssets\\.codebuddy\\skills\\openspec-propose\n",
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
  });

  it("keeps child tool calls collapsed until requested", () => {
    const parent = makeTool({
      id: "parent",
      call_id: "parent-call",
      name: "Task",
      kind: "task",
      summary: "parent detail",
    });
    const child = makeTool({
      id: "child",
      call_id: "child-call",
      parent_call_id: "parent-call",
      name: "Child Read",
      summary: "child detail",
    });
    const childToolsByParent = new Map([["parent-call", [child]]]);

    const { container, getByText } = render(
      <ToolCallCard
        tool={parent}
        childToolsByParent={childToolsByParent}
        nested={false}
        onPermissionSelect={() => {}}
      />,
    );

    expect(container.textContent).toContain("1 个工具调用");
    expect(container.textContent).not.toContain("child detail");

    fireEvent.click(getByText("1 个工具调用"));
    expect(container.textContent).toContain("child detail");
  });

  it("shows permission actions for running execute tools", () => {
    const tool = makeTool({
      call_id: "call-bash",
      status: "Running",
      kind: "execute",
      name: "`ls -la /g/kothbot/ 2>&1`",
      raw_input: JSON.stringify({ command: "ls -la /g/kothbot/ 2>&1" }),
      permission_options: [
        { id: "allow", label: "Allow", kind: "AllowOnce" },
        { id: "reject", label: "Reject", kind: "RejectOnce" },
      ],
    });
    let selected: string | null = null;
    const { getByText } = render(
      <ToolCallCard
        tool={tool}
        nested={false}
        onPermissionSelect={(_, optionId) => {
          selected = optionId;
        }}
      />,
    );

    fireEvent.click(getByText("Allow"));

    expect(selected).toBe("allow");
  });

  it("shows a stop action for stoppable running command tools", () => {
    const tool = makeTool({
      call_id: "call-long-bash",
      status: "Running",
      kind: "execute",
      name: "Bash",
      raw_input: JSON.stringify({ command: "pnpm run dev" }),
      can_stop: true,
      stop_kind: "terminal",
    });
    const onStopTool = vi.fn();
    const { getByRole } = render(
      <ToolCallCard
        tool={tool}
        nested={false}
        onPermissionSelect={() => {}}
        onStopTool={onStopTool}
      />,
    );

    fireEvent.click(getByRole("button", { name: "停止工具调用" }));

    expect(onStopTool).toHaveBeenCalledWith("call-long-bash");
  });

  it("does not show a stop action for running command tools without a stop handle", () => {
    const tool = makeTool({
      call_id: "call-background-bash",
      status: "Running",
      kind: "execute",
      name: "Bash",
      raw_input: JSON.stringify({ command: "pnpm run dev" }),
    });
    const { container } = render(
      <ToolCallCard
        tool={tool}
        nested={false}
        onPermissionSelect={() => {}}
        onStopTool={vi.fn()}
      />,
    );

    expect(container.querySelector(".tc-stop-turn-btn")).toBeNull();
  });
});

describe("ToolCallCard tracker-confirmed diffs", () => {
  it("preserves original hunk line numbers in compact previews", () => {
    const patch = previewToCompactPatch({
      path: "openspec/changes/accelerate-pipeline-execution/tasks.md",
      hunks: [
        {
          heading: "@@ -40,1 +40,1 @@",
          lines: [
            {
              kind: "Removed",
              content:
                "- [x] 6.1 修改 `backend/app/config.py` 将 `cpu_worker_concurrency: int = 1` 改为 `cpu_worker_concurrency: int = 2`",
            },
            {
              kind: "Added",
              content:
                "- [x] 6.1 修改 `backend/app/config.py` 将 `cpu_worker_concurrency: int = 1` 改为 `cpu_worker_concurrency: int = 4`",
            },
          ],
        },
      ],
    });

    expect(patch).toContain("@@ -40 +40 @@");
    expect(patch).not.toContain("@@ -1 +1 @@");
  });

  it("does not classify read tool with diff_previews as editing", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "read",
      name: "Read",
      diff_paths: ["/test/docs/editor-subsystem-design.md"],
      diff_previews: [
        {
          path: "/test/docs/editor-subsystem-design.md",
          hunks: [
            {
              heading: "@@ -1,3 +1,4 @@",
              lines: [
                { kind: "Context", content: "line1" },
                { kind: "Added", content: "new line" },
              ],
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    const verb = container.querySelector(".tc-verb");
    const added = container.querySelector(".tc-diff-added");
    expect(verb!.textContent).toBe("已探索");
    expect(added).toBeNull();
  });

  it("does not classify bash tool with tracked diffs as editing", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "bash",
      name: "Bash",
      summary: "Run build",
      diff_paths: ["/test/dist/app.js"],
      diff_previews: [
        {
          path: "/test/dist/app.js",
          hunks: [
            {
              heading: "@@ -1,1 +1,1 @@",
              lines: [{ kind: "Added", content: "bundle" }],
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    const verb = container.querySelector(".tc-verb");
    const added = container.querySelector(".tc-diff-added");
    expect(verb!.textContent).toBe("已运行");
    expect(added).toBeNull();
  });

  it("classifies git checkout pathspec commands as editing when tracked files changed", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command:
          'cd "d:/work/InfiniteCanvasOL" && git checkout -- frontend/src/components/InfiniteCanvas.tsx',
      }),
      terminal_output: { exit_code: 0, output: "Revert InfiniteCanvas.tsx changes" },
      diff_paths: ["frontend/src/components/InfiniteCanvas.tsx"],
      diff_previews: [
        {
          path: "frontend/src/components/InfiniteCanvas.tsx",
          hunks: [
            {
              heading: "@@ -1,1 +1,1 @@",
              lines: [
                { kind: "Removed", content: "old" },
                { kind: "Added", content: "new" },
              ],
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已编辑");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "frontend/src/components/InfiniteCanvas.tsx",
    );
    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+1");
    expect(container.querySelector(".tc-diff-removed")?.textContent).toBe("-1");

    fireEvent.click(container.querySelector(".tc-header-line")!);
    expect(container.querySelector(".tc-shell-panel")).toBeNull();
    expect(container.querySelector(".tc-diff-preview")).toBeTruthy();
  });

  it("keeps git checkout pathspec commands as executed when no tracked file changed", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command:
          'cd "d:/work/InfiniteCanvasOL" && git checkout -- frontend/src/components/InfiniteCanvas.tsx',
      }),
      terminal_output: { exit_code: 0, output: "" },
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
  });

  it("shows exploration path for Get-ChildItem command headers", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command: "Get-ChildItem -Path D:\\work\\kodex\\apps\\desktop\\ui -Depth 1",
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已探索");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("D:/work/kodex/apps/desktop/ui");
  });

  it("classifies PowerShell exploration command wrappers as explored paths", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command:
          '"C:\\Program Files\\PowerShell\\7\\pwsh.exe" -Command "Get-ChildItem \\"D:\\work\\kodex\\frontend\\node_modules\\" -Directory -ErrorAction SilentlyContinue"',
      }),
      terminal_output: { exit_code: 0, output: "node_modules NOT found" },
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已探索");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "D:/work/kodex/frontend/node_modules",
    );
  });

it("classifies Codex PowerShell Set-Content command wrappers as edited paths", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command: [
          "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
          "-Command",
          'if (-not (Test-Path "docs")) { New-Item -ItemType Directory -Path "docs" -Force | Out-Null }; $guideContent = @"\n# Guide\n\nSet-Content -Path "fake.md"\n"@; Set-Content -Path "docs/windows-guide.md" -Value $guideContent -Encoding UTF8',
        ],
      }),
      terminal_output: { exit_code: 0, output: "" },
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    // No reviewable patch payload — finished verb falls back to 已运行.
    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("docs/windows-guide.md");
  });

  it("renders shell-wrapped apply_patch commands as editing diffs", () => {
    const command = [
      "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
      "-Command",
      "@'\n*** Begin Patch\n*** Update File: frontend/src/pages/WorkbenchPage.tsx\n@@\n-const oldValue = 1\n+const oldValue = 2\n*** End Patch\n'@ | apply_patch",
    ];
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      terminal_output: { exit_code: 0, output: "Done" },
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已编辑");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "frontend/src/pages/WorkbenchPage.tsx",
    );
    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+1");
    expect(container.querySelector(".tc-diff-removed")?.textContent).toBe("-1");

    fireEvent.click(container.querySelector(".tc-header-line")!);

    expect(container.querySelector(".tc-shell-panel")).toBeNull();
    expect(container.querySelector(".tc-diff-preview")).toBeTruthy();
  });

it("classifies shell heredoc file writes as edits", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command: "cat > AGENTS.md << 'ENDOFFILE'\n# Repository Guidelines\nENDOFFILE",
      }),
      terminal_output: { exit_code: 0, output: "" },
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("AGENTS.md");
  });

  it("does not use shell heredoc markup body as edit paths", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command:
          "cat >> /Users/kothchen/code/hotnovel/web/app.js << 'JS_EOF'\n" +
          "render(`\n" +
          "  <main class=\"space-y-4\">\n" +
          "    <h2>查看某日报告</h2>\n" +
          "    <label class=\"block\">日期</label>\n" +
          "  </main>\n" +
          "`);\n" +
          "JS_EOF",
      }),
      terminal_output: { exit_code: 0, output: "wrote app.js" },
    });

const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "/Users/kothchen/code/hotnovel/web/app.js",
    );
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("</h2>");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("</main>");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("<label");
  });

  it("classifies python heredoc write_text as an edit", () => {
    const command =
      "python3 - <<'PY'\n" +
      "from pathlib import Path\n" +
      "path = Path('crates/app-core/src/application/repository.rs')\n" +
      "text = path.read_text()\n" +
      "old_prompt = '''x'''\n" +
      "text = text.replace(old_prompt, 'y', 1)\n" +
      "path.write_text(text)\n" +
      "print('repository.rs updated')\n" +
      "PY";
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      terminal_output: { exit_code: 0, output: "" },
    });

const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "crates/app-core/src/application/repository.rs",
    );
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("PY");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("write_text");
  });

it("classifies python heredoc read-modify-write with markup in triple-quoted replace as an edit", () => {
    const command =
      "python3 - <<'PY'\n" +
      "from pathlib import Path\n" +
      "\n" +
      "# Fix SessionList.test.tsx mock placement\n" +
      "path = Path('apps/desktop/ui/src/features/session/SessionList.test.tsx')\n" +
      "text = path.read_text()\n" +
      "# fix broken plugin-dialog mock\n" +
      "text = text.replace(\n" +
      "'''vi.mock(\"@tauri-apps/plugin-dialog\", () => ({\n" +
      "  open: vi.fn(),\n" +
      "  }));\n" +
      "''',\n" +
      "'''vi.mock(\"@tauri-apps/plugin-dialog\", () => ({\n" +
      "  open: vi.fn(),\n" +
      "}));\n" +
      "\n" +
      "vi.mock(\"../../lib/confirm\", () => ({\n" +
      "  appConfirm: vi.fn(),\n" +
      "  archiveWorkspaceConfirmRequest: (label: string) => ({ label }),\n" +
      "}));\n" +
      "''',\n" +
      "1,\n" +
      ")\n" +
      "path.write_text(text)\n" +
      "print('done')\n" +
      "PY";
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      terminal_output: { exit_code: 0, output: "" },
    });

const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "apps/desktop/ui/src/features/session/SessionList.test.tsx",
    );
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("plugin-dialog");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("lib/confirm");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("write_text");
  });

  it("classifies node heredoc writeFile as an edit", () => {
    const command =
      "node - << 'EOF'\n" +
      "const fs = require('fs')\n" +
      "fs.writeFileSync('src/main.rs', 'fn main() {}')\n" +
      "EOF";
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      terminal_output: { exit_code: 0, output: "" },
    });

const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("src/main.rs");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("EOF");
  });

  it("still skips non-writing python heredocs", () => {
    const command =
      "python3 - << 'PY'\n" +
      "print('hello world')\n" +
      "from pathlib import Path\n" +
      "Path('README.md').read_text()\n" +
      "PY";
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      terminal_output: { exit_code: 0, output: "hello world" },
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).not.toBe("已编辑");
  });

  it("does not classify non-writing shell heredocs with markup as edits", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({
        command: "node <<'JS'\nconsole.log('<main>preview</main>')\nJS",
      }),
      terminal_output: { exit_code: 0, output: "<main>preview</main>" },
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
  });

  it("does not let command stdout paths override heredoc write targets", () => {
    const command =
      "cat > /Users/kothchen/code/hotnovel/probe2.mjs << 'JS_EOF'\n" +
      "import { resolve } from \"node:path\";\n" +
      "console.log(\"here:\", import.meta.url);\n" +
      "JS_EOF\n" +
      "node probe2.mjs 2>&1";
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      raw_output: JSON.stringify({
        aggregated_output:
          "here: /Users/kothchen/code/hotnovel/probe2.mjs\\ncwd: /Users/kothchen/code/hotnovel\\nfiles at ../../..:\\n  /Users/kothchen/web -> MISSING\\n",
      }),
    });

const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "/Users/kothchen/code/hotnovel/probe2.mjs",
    );
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("/ncwd");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("/Users/kothchen/web");
  });

  it("does not let stack trace source locations override heredoc write targets", () => {
    const command =
      "cat > /Users/kothchen/code/hotnovel/probe3.mjs << 'JS_EOF'\n" +
      "console.log(\"root(\"../..\")  :\", \"broken\");\n" +
      "JS_EOF\n" +
      "node probe3.mjs";
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      raw_output: JSON.stringify({
        aggregated_output:
          "file:///Users/kothchen/code/hotnovel/probe3.mjs:6\\nconsole.log(\"root(\"../..\")  :\", resolve(fakeIndex, \"../..\"));\\n",
      }),
    });

const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "/Users/kothchen/code/hotnovel/probe3.mjs",
    );
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("file://");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toContain("../..");
  });

  it("classifies completed same-command temporary probe writes as executed", () => {
    const command =
      "cat > /Users/kothchen/code/hotnovel/probe3.mjs << 'JS_EOF'\n" +
      "console.log('probe');\n" +
      "JS_EOF\n" +
      "node probe3.mjs\n" +
      "rm probe3.mjs";
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command }),
      raw_output: JSON.stringify({ cwd: "/Users/kothchen/code/hotnovel" }),
      terminal_output: { exit_code: 0, output: "probe\n" },
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).not.toBe(
      "/Users/kothchen/code/hotnovel/probe3.mjs",
    );
  });

  it("renders CodeBuddy raw_output changes unified_diff as editing diffs", () => {
    const rawOutput = JSON.stringify({
      call_id: "call_123",
      changes: {
        "D:\\work\\ArashiIconAIGenTool\\frontend\\src\\features\\workbench\\workbenchUtils.ts": {
          move_path: null,
          type: "update",
          unified_diff:
            "@@ -1,2 +1,2 @@\n-import type { AssetRecord } from '@/types'\n+import type { AssetRecord, PipelineStage } from '@/types'\n \n@@ -56,2 +56,5 @@\n export function getAssetStage(asset: AssetRecord) {\n+  const metadataValue = asset.metadata?.stage_completion_order\n+  if (!metadataValue) return null\n   return asset.stage\n",
        },
      },
    });
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      raw_output: rawOutput,
    });

    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已编辑");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "D:/work/ArashiIconAIGenTool/frontend/src/features/workbench/workbenchUtils.ts",
    );
    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+3");
    expect(container.querySelector(".tc-diff-removed")?.textContent).toBe("-1");

    fireEvent.click(container.querySelector(".tc-header-line")!);
    expect(container.querySelector(".tc-diff-preview")).toBeTruthy();
    expect(container.textContent).not.toContain('"unified_diff"');
  });

  it("classifies parsed read command wrappers as exploration", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "Read UNREAL_SETUP.md",
      raw_input: JSON.stringify({
        command: [
          "/bin/zsh",
          "-lc",
          "echo '=== FIRST COPY §3-§5 (155-265) ==='; awk 'NR>=155 && NR<=265' docs/UNREAL_SETUP.md",
        ],
        cwd: "/Users/kothchen/code/automesh",
        file_path: "/Users/kothchen/code/automesh/docs/UNREAL_SETUP.md",
        parsed_cmd: [
          {
            type: "read",
            path: "/Users/kothchen/code/automesh/docs/UNREAL_SETUP.md",
            name: "UNREAL_SETUP.md",
          },
        ],
      }),
      raw_output: JSON.stringify({
        formatted_output: "=== FIRST COPY §3-§5 (155-265) ===\nline 155\nline 156",
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已探索");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "/Users/kothchen/code/automesh/docs/UNREAL_SETUP.md",
    );
    expect(container.querySelector(".tc-diff-added")).toBeNull();
    expect(container.querySelector(".tc-diff-removed")).toBeNull();
  });

  it("classifies common read-only shell commands as exploration", () => {
    const cases = [
      { command: "awk 'NR>=155 && NR<=265' docs/UNREAL_SETUP.md", title: "docs/UNREAL_SETUP.md" },
      { command: 'grep -n "^## " docs/UNREAL_SETUP.md', title: "docs/UNREAL_SETUP.md" },
      { command: "rg --files apps/desktop/ui", title: "apps/desktop/ui" },
      { command: "sed -n '155,265p' docs/UNREAL_SETUP.md", title: "docs/UNREAL_SETUP.md" },
      {
        command:
          'rg "session_send_prompt|sendPrompt" apps/desktop/ui/src/lib/tauri.ts -n -A 5',
        title: "apps/desktop/ui/src/lib/tauri.ts",
      },
    ];

    for (const testCase of cases) {
      const tool = makeTool({
        status: "Succeeded",
        kind: "execute",
        name: "tool",
        raw_input: JSON.stringify({ command: testCase.command }),
      });
      const { container, unmount } = render(
        <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
      );

      expect(container.querySelector(".tc-verb")!.textContent).toBe("已探索");
      expect(container.querySelector(".tc-cmd")!.textContent).toBe(testCase.title);
      unmount();
    }
  });

  it("classifies Get-Content and Test-Path commands as exploration", () => {
    const cases = [
      {
        command: "Get-Content -Path apps/desktop/ui/src/features/tooling/ToolCallCard.tsx",
        title: "apps/desktop/ui/src/features/tooling/ToolCallCard.tsx",
      },
      {
        command: 'Test-Path "D:\\work\\kodex\\apps\\desktop\\ui\\package.json"',
        title: "D:/work/kodex/apps/desktop/ui/package.json",
      },
    ];

    for (const testCase of cases) {
      const tool = makeTool({
        status: "Succeeded",
        kind: "execute",
        name: "tool",
        raw_input: JSON.stringify({ command: testCase.command }),
      });
      const { container, unmount } = render(
        <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
      );

      expect(container.querySelector(".tc-verb")!.textContent).toBe("已探索");
      expect(container.querySelector(".tc-cmd")!.textContent).toBe(testCase.title);
      unmount();
    }
  });

  it("shows exploration path in read tool headers", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "read",
      name: "Read",
      raw_input: JSON.stringify({ file_path: "apps/desktop/ui/src/features/tooling/ToolCallCard.tsx" }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已探索");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "apps/desktop/ui/src/features/tooling/ToolCallCard.tsx",
    );
  });

  it("renders CodeBuddy exploration arrays as a compact result panel", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "read",
      name: "List",
      summary: "d:/work/InfiniteCanvasOL",
      detail_text: "/work/InfiniteCanvasOL",
      raw_output: JSON.stringify([
        "d:\\work\\InfiniteCanvasOL\\frontend\\node_modules\\listenercount\\circle.yml",
        "d:\\work\\InfiniteCanvasOL\\frontend\\node_modules\\reusify\\.github\\workflows\\ci.yml",
      ]),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    fireEvent.click(container.querySelector(".tc-header-line")!);

    expect(container.querySelector(".tc-shell-panel")).toBeTruthy();
    expect(container.querySelector(".tc-shell-label")?.textContent).toBe("Explore");
    expect(container.querySelector(".tc-shell-command")?.textContent).toContain(
      "d:/work/InfiniteCanvasOL",
    );
    expect(container.textContent).toContain(
      "d:/work/InfiniteCanvasOL/frontend/node_modules/listenercount/circle.yml",
    );
    expect(container.textContent).not.toContain('["d:\\\\work');
  });

it("shows diff stats for tracker-confirmed changes", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      diff_paths: ["/test/foo.rs"],
      diff_previews: [
        {
          path: "/test/foo.rs",
          hunks: [
            {
              heading: "@@ -1,3 +1,4 @@",
              lines: [
                { kind: "Added", content: "line1" },
                { kind: "Added", content: "line2" },
                { kind: "Removed", content: "old" },
              ],
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    const added = container.querySelector(".tc-diff-added");
    const removed = container.querySelector(".tc-diff-removed");
    expect(added).toBeTruthy();
    expect(removed).toBeTruthy();
  });

  it("expands editing cards to the diff only", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      summary: "Edited file",
      detail_text: "extra detail that should stay hidden",
      raw_output: "Successfully updated file",
      diff_paths: ["D:/work/kodex/crates/session-store/src/session_store/tests.rs"],
      diff_previews: [
        {
          path: "D:/work/kodex/crates/session-store/src/session_store/tests.rs",
          hunks: [
            {
              heading: "@@ -1,1 +1,1 @@",
              lines: [
                { kind: "Removed", content: "old" },
                { kind: "Added", content: "new" },
              ],
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    fireEvent.click(container.querySelector(".tc-header-line")!);

    expect(container.querySelector(".tc-diff-preview")).toBeTruthy();
    expect(container.querySelector(".tc-cmd-detail")).toBeNull();
    expect(container.querySelector(".tc-file-path")).toBeNull();
    expect(container.querySelector(".tc-output-block")).toBeNull();
    expect(container.querySelector(".tc-shell-panel")).toBeNull();
    expect(container.textContent).not.toContain("extra detail that should stay hidden");
    expect(container.textContent).not.toContain("Successfully updated file");
  });

  it("shows zero removed count for added-only tracker-confirmed changes", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      diff_paths: ["/test/foo.rs"],
      diff_previews: [
        {
          path: "/test/foo.rs",
          hunks: [
            {
              heading: "@@ -1,1 +1,2 @@",
              lines: [{ kind: "Added", content: "line1" }],
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+1");
    expect(container.querySelector(".tc-diff-removed")?.textContent).toBe("-0");
    expect(container.querySelector(".tc-cmd")?.textContent).toBe("/test/foo.rs");
  });

  it("shows zero added count for removed-only tracker-confirmed changes", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      diff_paths: ["/test/foo.rs"],
      diff_previews: [
        {
          path: "/test/foo.rs",
          hunks: [
            {
              heading: "@@ -1,2 +1,1 @@",
              lines: [{ kind: "Removed", content: "old" }],
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+0");
    expect(container.querySelector(".tc-diff-removed")?.textContent).toBe("-1");
  });

  it("shows large added-only stats for confirmed created files", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      diff_paths: ["/test/generated.py"],
      diff_previews: [
        {
          path: "/test/generated.py",
          hunks: [
            {
              heading: "ACP diff",
              lines: Array.from({ length: 180 }, (_, index) => ({
                kind: "Added" as const,
                content: `line ${index + 1}`,
              })),
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+180");
    expect(container.querySelector(".tc-diff-removed")?.textContent).toBe("-0");
  });

  it("does not show bogus whole-file addition stats for edit tools", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      diff_paths: ["/test/app-smoke.spec.ts"],
      diff_previews: [
        {
          path: "/test/app-smoke.spec.ts",
          hunks: [
            {
              heading: "@@ -1,3 +1,904 @@",
              lines: Array.from({ length: 904 }, (_, index) => ({
                kind: "Added" as const,
                content: `line ${index + 1}`,
              })),
            },
          ],
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-diff-added")).toBeNull();
    expect(container.querySelector(".tc-diff-removed")).toBeNull();
    expect(container.querySelector(".tc-diff-preview")).toBeNull();
  });

  it("falls back to raw_input old_string/new_string when previews are missing", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      raw_input: JSON.stringify({
        file_path: "/test/app-smoke.spec.ts",
        old_string:
          "async function clickCanvasNewMenuItem(page: Page, itemText: string) {\n  await pane.click({ button: 'right' });\n  await page.getByText(itemText, { exact: true }).click();\n}",
        new_string:
          "async function clickCanvasNewMenuItem(page: Page, itemText: string) {\n  await page.keyboard.press('Escape');\n  await pane.evaluate((el) => el.dispatchEvent(new MouseEvent('contextmenu')));\n  await page.getByText(itemText, { exact: true }).click({ timeout: 5_000 });\n}",
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+3");
    expect(container.querySelector(".tc-diff-removed")?.textContent).toBe("-2");
  });

it("classifies CodeBuddy file replacement payloads as editing even when presented as a command", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "{",
      summary: "{",
      raw_input: JSON.stringify({
        file_path: "d:\\work\\InfiniteCanvasOL\\.ci\\scripts\\deploy_remote_prd.py",
        new_string: "def upload_tree_atomic():\n    return uploaded_files",
      }),
      raw_output: JSON.stringify({ ok: true }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    // Path is still treated as an edit target, but finished verb needs a reviewable diff.
    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "d:/work/InfiniteCanvasOL/.ci/scripts/deploy_remote_prd.py",
    );

    fireEvent.click(container.querySelector(".tc-header-line")!);

    expect(container.querySelector(".tc-shell-panel")).toBeTruthy();
    expect(container.textContent).toContain(
      "d:/work/InfiniteCanvasOL/.ci/scripts/deploy_remote_prd.py",
    );
    expect(container.textContent).not.toContain("def upload_tree_atomic");
  });

  it("classifies persisted truncated CodeBuddy replacement payloads as editing", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "{",
      summary: "{",
      raw_input:
        '{\n  "file_path": "d:\\\\work\\\\InfiniteCanvasOL\\\\.ci\\\\scripts\\\\deploy_remote_prd.py",\n  "new_string": "def upload_tree_atomic():\\n    return uploaded_files',
      raw_output: JSON.stringify({ ok: true }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "d:/work/InfiniteCanvasOL/.ci/scripts/deploy_remote_prd.py",
    );

    fireEvent.click(container.querySelector(".tc-header-line")!);

    expect(container.querySelector(".tc-shell-panel")).toBeTruthy();
    expect(container.textContent).not.toContain("def upload_tree_atomic");
  });

  it("does not fall back to raw_input when it looks like fragment to whole file", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      raw_input: JSON.stringify({
        file_path: "/test/app-smoke.spec.ts",
        old_string: "function target() {\n  return 1;\n}",
        new_string: Array.from({ length: 904 }, (_, index) => `line ${index + 1}`).join("\n"),
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-diff-added")).toBeNull();
    expect(container.querySelector(".tc-diff-removed")).toBeNull();
  });

  it("read tool with path containing editor is not classified as editing without diffs", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "read",
      name: "docs/editor-subsystem-design.md",
      raw_input: '{"file_path":"docs/editor-subsystem-design.md"}',
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    const verb = container.querySelector(".tc-verb");
    expect(verb!.textContent).toBe("已探索");
  });

  it("renders detail text and logs when expanded", () => {
    const tool = makeTool({
      status: "Running",
      detail_text: "step one\nstep two",
      logs: [
        { title: "Requested", body: "探索项目结构和状态" },
        { title: "Agent", body: "searched files" },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    fireEvent.click(container.querySelector(".tc-header-line")!);

    expect(container.textContent).toContain("step one");
    expect(container.textContent).toContain("step two");
    expect(container.textContent).not.toContain("Requested");
    expect(container.textContent).toContain("searched files");
  });

  it("renders DSH apply_patch input as a diff", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "apply_patch",
      raw_input: JSON.stringify({
        input:
          "*** Begin Patch\n*** Update File: src/a.css\n@@\n .a {\n-  margin: 0;\n+  padding: 4px;\n }\n*** End Patch",
      }),
      raw_output: "Success. Updated the following files:\nM D:\\src\\a.css",
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    expect(container.textContent).toContain("已编辑");
    expect(container.querySelector(".tc-diff-added")?.textContent).toBe("+1");
    fireEvent.click(container.querySelector(".tc-header-line")!);
    expect(container.querySelector(".tc-diff-preview")).not.toBeNull();
    expect(container.querySelector(".tc-shell-panel")).toBeNull();
  });

  it("strips progress chatter and read envelopes from expanded output", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "read",
      name: "read",
      raw_input: JSON.stringify({ file_path: "src/a.css" }),
      raw_output:
        "<path>D:\\a.css</path>\n<type>file</type>\n<content>\n1: .a {\n2:   color: red;\n</content>",
      logs: [
        { title: "Requested", body: "read src/a.css" },
        { title: "已完成", body: "completed" },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );
    fireEvent.click(container.querySelector(".tc-header-line")!);
    const text = container.textContent ?? "";
    expect(text).toContain("color: red;");
    expect(text).not.toContain("Requested");
    expect(text).not.toContain("completed");
    expect(text).not.toContain("<path>");
    expect(text).not.toContain("1: ");
  });

  it("renders command tools as a shell panel when expanded", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "tool",
      raw_input: JSON.stringify({ command: "Get-ChildItem -Path ." }),
      terminal_output: { exit_code: 0, output: "Name\n----\nindex.ts\n" },
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    const header = container.querySelector(".tc-header-line") as HTMLButtonElement;
    expect(header).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(header);

    expect(header).toHaveAttribute("aria-expanded", "true");
    expect(container.querySelector(".tc-shell-panel")).toBeTruthy();
    expect(container.textContent).toContain("Shell");
    expect(container.textContent).toContain("$ Get-ChildItem -Path .");
    expect(container.textContent).toContain("Name");
    expect(container.textContent).toContain("成功");
  });

  it("renders explore tools as a shell-style panel when expanded", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "read",
      name: "Read",
      summary: "apps/desktop/ui/src/features/tooling/ToolCallCard.tsx",
      raw_input: JSON.stringify({
        file_path: "apps/desktop/ui/src/features/tooling/ToolCallCard.tsx",
      }),
      raw_output: "export function ToolCallCard() {}",
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    fireEvent.click(container.querySelector(".tc-header-line")!);

    expect(container.querySelector(".tc-shell-panel")).toBeTruthy();
    expect(container.querySelector(".tc-shell-label")?.textContent).toBe("Explore");
    expect(container.querySelector(".tc-shell-command")?.textContent).toContain(
      "apps/desktop/ui/src/features/tooling/ToolCallCard.tsx",
    );
    expect(container.textContent).toContain("export function ToolCallCard() {}");
    expect(container.textContent).toContain("成功");
  });

  it("uses command summary instead of truncated JSON fragments in the shell header", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "execute",
      name: "Terminal",
      summary: 'openspec status --change "accelerate-pipeline-execution" --json',
      raw_input:
        '{"content":"## ADDED Requirements\\nsource mask | result mask\\nmore text"',
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      'openspec status --change "accelerate-pipeline-execution" --json',
    );
  });

it("uses edit paths from tool logs when raw_input was truncated before file_path", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Write",
      summary: "{",
      raw_input:
        '{"content":"## ADDED Requirements\\nsource mask | result mask\\nmore text"',
      logs: [
        {
          title: "Update",
          body: "编辑 openspec/changes/accelerate-pipeline-execution/specs/pipeline-execution/spec.md",
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "openspec/changes/accelerate-pipeline-execution/specs/pipeline-execution/spec.md",
    );
  });

  it("keeps windows edit log paths that contain a backslash-n sequence", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Write",
      summary: "{",
      raw_input: '{"content":"truncated"',
      logs: [
        {
          title: "Update",
          body: "编辑 C:\\new\\file.ts",
        },
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("C:/new/file.ts");
  });

  it("shows completed edit tools without reviewable diffs as 已运行", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "edit",
      name: "Edit",
      summary: "/Users/kothchen/code/Kodex/apps/desktop/ui/src/features/workbench/Workbench.css",
      diff_paths: [
        "/Users/kothchen/code/Kodex/apps/desktop/ui/src/features/workbench/Workbench.css",
      ],
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已运行");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "/Users/kothchen/code/Kodex/apps/desktop/ui/src/features/workbench/Workbench.css",
    );
    expect(container.querySelector(".tc-diff-added")).toBeNull();
    expect(container.querySelector(".tc-diff-removed")).toBeNull();

    fireEvent.click(container.querySelector(".tc-header-line")!);
    expect(container.querySelector(".tc-shell-panel")).toBeTruthy();
    expect(container.querySelector(".tc-shell-command")?.textContent).toContain(
      "Edit /Users/kothchen/code/Kodex/apps/desktop/ui/src/features/workbench/Workbench.css",
    );
  });

  it("hides raw JSON from primary command output when terminal output exists", () => {
    const tool = makeTool({
      status: "Succeeded",
      kind: "bash",
      name: "Bash",
      raw_input: JSON.stringify({ command: "pwsh -Command Get-ChildItem" }),
      terminal_output: { exit_code: 0, output: "loop.py\nruntime_status.py\n" },
      raw_output: JSON.stringify({
        aggregated_output: "loop.py\\nruntime_status.py\\n",
        call_id: "call-1",
        command: ["pwsh", "-Command", "Get-ChildItem"],
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    const header = container.querySelector(".tc-header-line") as HTMLButtonElement;
    fireEvent.click(header);

    expect(container.textContent).toContain("loop.py");
    expect(container.textContent).not.toContain("aggregated_output");

    fireEvent.click(container.querySelector(".tc-raw-toggle")!);
    expect(container.textContent).toContain("aggregated_output");
  });
});

describe("ToolCallCard – 生图/改图工具", () => {
  it("labels generate_image 已生图, previews exactly one image, titled by prompt", () => {
    const tool = makeTool({
      kind: "mcp__kodex-image__generate_image",
      name: "generate_image",
      status: "Succeeded",
      summary: "mcp__kodex_image__generate_image",
      raw_input: JSON.stringify({ prompt: "A clean technical diagram" }),
      raw_output: JSON.stringify({
        images: [
          {
            path: "file:///C:/Users/test/.kodex/generated-images/abc.png",
            saved_path: "C:\\Users\\test\\.kodex\\generated-images\\abc.png",
            mime_type: "image/png",
          },
        ],
        saved_dir: "C:\\Users\\test\\.kodex\\generated-images",
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已生图");
    // 标题是提示词，不是结果文件路径。
    expect(container.querySelector(".tc-cmd")!.textContent).toBe(
      "A clean technical diagram",
    );
    // path 与 saved_path 是同一张图的两种引用 —— 只渲染一张。
    const imgs = container.querySelectorAll(".tc-image-previews img");
    expect(imgs).toHaveLength(1);
    expect(imgs[0].getAttribute("src")).toContain("generated-images");

    // 转换后的 URL 加载失败时回退到原始引用，绝不留坏图占位。
    const img = imgs[0] as HTMLImageElement;
    fireEvent.error(img);
    expect(img.getAttribute("src")).toBe(
      "file:///C:/Users/test/.kodex/generated-images/abc.png",
    );
  });

  it("labels edit_image 已改图 and previews only the result, not the source image", () => {
    const tool = makeTool({
      kind: "mcp__kodex-image__edit_image",
      name: "edit_image",
      status: "Succeeded",
      raw_input: JSON.stringify({
        image_path: "C:\\Users\\test\\hair_edit_source.jpg",
        prompt: "换个发型",
      }),
      raw_output: JSON.stringify({
        mime_type: "image/png",
        path: "file:///C:/Users/test/.kodex/generated-images/ed.png",
        revised_prompt: null,
        saved_path: "C:\\Users\\test\\.kodex\\generated-images\\ed.png",
        source: "C:\\Users\\test\\hair_edit_source.jpg",
      }),
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已改图");
    expect(container.querySelector(".tc-cmd")!.textContent).toBe("换个发型");
    // 改图只出一张结果图：path/saved_path 去重，source（送进去的原图）不渲染。
    const imgs = container.querySelectorAll(".tc-image-previews img");
    expect(imgs).toHaveLength(1);
    expect(imgs[0].getAttribute("src")).toContain("generated-images");
  });

  it("recovers image references from dsh text payloads", () => {
    // dsh 的工具结果常是随手写的文本（带 file:// 或本地路径），不是 MCP JSON。
    const tool = makeTool({
      kind: "kodex_image",
      name: "mcp__kodex_image__generate_image",
      status: "Succeeded",
      raw_output:
        "saved to file:///D:/work/out/generated-images/x1.png",
      detail_text: "D:/work/out/generated-images/x2.png",
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    expect(container.querySelector(".tc-verb")!.textContent).toBe("已生图");
    const imgs = container.querySelectorAll(".tc-image-previews img");
    expect(imgs).toHaveLength(2);
    expect(imgs[0].getAttribute("src")).toContain("generated-images");
  });

  it("shows 生图中 while running with no preview yet, and 失败 stays visible", () => {
    const running = makeTool({
      kind: "mcp__kodex-image__generate_image",
      name: "generate_image",
      status: "Running",
    });
    const runningView = render(
      <ToolCallCard tool={running} nested={false} onPermissionSelect={() => {}} />,
    );
    expect(runningView.container.querySelector(".tc-verb")!.textContent).toBe("生图中");
    expect(runningView.container.querySelector(".tc-image-previews")).toBeNull();
    runningView.unmount();

    const failed = makeTool({
      kind: "mcp__kodex-image__generate_image",
      name: "generate_image",
      status: "Failed",
    });
    const failedView = render(
      <ToolCallCard tool={failed} nested={false} onPermissionSelect={() => {}} />,
    );
    expect(failedView.container.querySelector(".tc-verb")!.textContent).toBe("生图失败");
  });

  it("opens a lightbox when a preview is clicked", () => {
    const tool = makeTool({
      kind: "mcp__kodex-image__generate_image",
      name: "generate_image",
      status: "Succeeded",
      raw_output: '{"images":[{"path":"data:image/png;base64,iVBORw0KGgo="}]}',
    });
    const { container } = render(
      <ToolCallCard tool={tool} nested={false} onPermissionSelect={() => {}} />,
    );

    // Scope to this render's container: earlier tests' DOM can still be in
    // document (no global RTL cleanup), so no document-wide role queries here.
    fireEvent.click(container.querySelector(".tc-image-preview")!);
    expect(container.querySelector(".tc-image-lightbox")).not.toBeNull();
    fireEvent.click(container.querySelector(".tc-image-lightbox")!);
    expect(container.querySelector(".tc-image-lightbox")).toBeNull();
  });
});
