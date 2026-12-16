import { describe, expect, it } from "vitest";
import type { ToolInvocation } from "../../types";
import {
  isPresentTool,
  presentedFiles,
  presentErrorText,
  presentHeaderTitle,
  presentVerb,
} from "./present-presentation";

function tool(overrides: Partial<ToolInvocation>): ToolInvocation {
  return { name: "present", status: "Succeeded", raw_input: null, raw_output: null, error: null, ...overrides } as ToolInvocation;
}

describe("present presentation", () => {
  it("recognizes the present tool", () => {
    expect(isPresentTool(tool({}))).toBe(true);
    expect(isPresentTool(tool({ name: "mcp__dsh__present" }))).toBe(true);
    expect(isPresentTool(tool({ name: "presenter" }))).toBe(false);
  });

  it("lists presented files with names and descriptions", () => {
    const t = tool({
      raw_input: JSON.stringify({
        files: [{ path: "C:\\Users\\me\\.kodex\\chats\\final.png", description: "结果图" }, { path: "docs/report.docx" }],
      }),
    });
    const files = presentedFiles(t);
    expect(files.map((f) => f.name)).toEqual(["final.png", "report.docx"]);
    expect(files[0]).toMatchObject({ description: "结果图", isImage: true });
    expect(files[1]).toMatchObject({ description: null, isImage: false });
    expect(presentHeaderTitle(t)).toBe("final.png, report.docx");
  });

  it("prefers the specific DSH reason over the bare error code", () => {
    const t = tool({
      status: "Failed",
      raw_output: 'Error: Cannot present C:",: file not found. Check the path, create the file if needed, and retry.',
      error: "FsError: FS_NOT_FOUND",
    });
    expect(presentErrorText(t)).toBe(
      'Cannot present C:",: file not found. Check the path, create the file if needed, and retry. (FsError: FS_NOT_FOUND)',
    );
    expect(presentVerb("Failed")).toBe("展示失败");
    expect(presentErrorText(tool({}))).toBeNull();
  });
});
