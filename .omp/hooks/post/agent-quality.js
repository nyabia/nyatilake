import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));

function editedPaths({ toolName, input, details }) {
  if (toolName === "write") return [details?.resolvedPath ?? input.path];
  if (toolName !== "edit" && toolName !== "apply_patch") return [];

  // Receipts name the destination of a move and work across edit modes.
  if (details?.perFileResults?.length) {
    return details.perFileResults.filter((file) => !file.isError).map((file) => file.move ?? file.path);
  }
  if (details?.move || details?.path) return [details.move ?? details.path];
  // omp derives `paths` from all hashline headers; replace-mode edits use `path`.
  return input.paths ?? [input.path];
}

async function runHook(ctx, hookEvent, paths = []) {
  const payload = {
    hook_event_name: hookEvent,
    session_id: ctx.sessionManager.getSessionId(),
    cwd: ctx.cwd,
    tool_name: "omp",
    tool_input: { paths },
  };
  const child = Bun.spawn(["just", "agent-hook"], {
    cwd: root,
    stdin: new Blob([JSON.stringify(payload)]),
    stdout: "pipe",
    stderr: "pipe",
  });
  const [code, stdout, stderr] = await Promise.all([
    child.exited,
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
  ]);
  if (code !== 0) throw new Error(stderr.trim() || `exited with status ${code}`);
  return stdout.trim() ? JSON.parse(stdout).systemMessage : undefined;
}

export default function agentQuality(pi) {
  pi.on("tool_result", async (event, ctx) => {
    if (event.isError) return;
    const paths = editedPaths(event).filter((path) => typeof path === "string" && path && !/^\w+:\/\//.test(path));
    if (!paths.length) return;
    try {
      await runHook(ctx, "PostToolUse", paths);
    } catch (error) {
      const text = `The file operation succeeded, but just agent-hook failed: ${error.message}`;
      return { isError: true, content: [...event.content, { type: "text", text }] };
    }
  });

  pi.on("agent_end", async (event, ctx) => {
    if (event.willContinue || event.awaitingAsyncWork) return;
    try {
      const warning = await runHook(ctx, "Stop");
      if (warning) pi.sendMessage({ customType: "agent-quality", content: warning, display: true, excludeFromContext: true });
    } catch (error) {
      const text = `End-of-task check (just agent-hook) failed: ${error.message}`;
      // agent_end is a notification, not a veto. Show the diagnostic now and
      // retain it for the next prompt without requesting another model turn.
      ctx.ui.notify(text, "error");
      pi.sendMessage({ customType: "agent-quality", content: text, display: true }, { deliverAs: "nextTurn" });
    }
  });
}
