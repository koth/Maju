import type { ToolInvocation, ToolStatus } from "../../types";

/** One file declared by DSH's `present` tool. */
export interface PresentedFile {
  path: string;
  name: string;
  description: string | null;
  isImage: boolean;
}

const IMAGE_EXTENSION = /\.(?:png|jpe?g|gif|webp|bmp|avif|svg)$/i;

/** DSH `present` (deliverable publishing). ACP names it `present`; MCP-style
 *  prefixes such as `mcp__dsh__present` are accepted too. */
export function isPresentTool(tool: ToolInvocation): boolean {
  const name = (tool.name ?? "").trim().toLowerCase();
  return name === "present" || /(^|__)present$/.test(name);
}

export function presentVerb(status: ToolStatus): string {
  if (status === "Failed") return "展示失败";
  if (status === "Interrupted") return "已中断";
  if (status === "Running" || status === "Pending") return "展示中";
  return "已展示";
}

function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

/** Files from the call input (`{ files: [{ path, description? }] }`). */
export function presentedFiles(tool: ToolInvocation): PresentedFile[] {
  if (!tool.raw_input) return [];
  let input: unknown;
  try {
    input = JSON.parse(tool.raw_input);
  } catch {
    return [];
  }
  const files = (input as { files?: unknown })?.files;
  if (!Array.isArray(files)) return [];
  const result: PresentedFile[] = [];
  for (const entry of files) {
    if (!entry || typeof entry !== "object") continue;
    const path = (entry as { path?: unknown }).path;
    if (typeof path !== "string" || !path.trim()) continue;
    const description = (entry as { description?: unknown }).description;
    result.push({
      path: path.trim(),
      name: baseName(path.trim()),
      description: typeof description === "string" && description.trim() ? description.trim() : null,
      isImage: IMAGE_EXTENSION.test(path.trim()),
    });
  }
  return result;
}

/** Header title: the presented file names. */
export function presentHeaderTitle(tool: ToolInvocation): string | null {
  const files = presentedFiles(tool);
  if (files.length === 0) return null;
  return files.map((file) => file.name).join(", ");
}

/**
 * The most specific failure text. DSH puts the human-readable reason in the
 * tool result ("Error: Cannot present X: file not found…") and only the bare
 * code in the error field ("FsError: FS_NOT_FOUND"); prefer the reason.
 */
export function presentErrorText(tool: ToolInvocation): string | null {
  if (tool.status !== "Failed") return null;
  const output = tool.raw_output?.trim();
  if (output) {
    const reason = output.replace(/^error:\s*/i, "").trim();
    if (reason) return tool.error ? `${reason} (${tool.error})` : reason;
  }
  return tool.error?.trim() || null;
}
