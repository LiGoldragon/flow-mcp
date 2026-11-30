# flow-mcp

A stdio MCP server that gives a thread the Flow Nexus's requests as two tools:
`flow`, the datom the `flow` command takes, and `flow_meta`, the datom
`flow-meta` takes. Each tool's one argument is `request`, that datom; the reply
is the Nexus's reply as datom text.

    flow-mcp <ordinary-socket> <meta-socket>

The harness's MCP configuration names the sockets. No environment variable
decides anything.

## The caller

The caller is never written by the model. It is taken from the harness's
stamp on each `tools/call`, or from the kernel.

- **Codex** stamps `_meta.threadId` and `_meta.sessionId` on every call.
- **Claude Code** stamps no session id. Its caller is this server's parent
  process, the Claude process, named by pid and start time.
- **A call with neither stamp** is refused before anything reaches the Nexus.

Until the Nexus takes a caller-attested send, it names the sender from this
server's own process. That works for Claude, whose server runs inside its
thread's process tree. Codex shares one server across threads, so a Codex
`Send` or `Remind` is refused here rather than sent as Unbound.

The contract pins are those of the Nexus the server talks to. A mismatched
Nexus refuses the greeting, and nothing is sent.
