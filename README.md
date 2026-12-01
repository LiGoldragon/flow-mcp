# flow MCP

One flow MCP runs beside each thread, started by its harness. The thread calls
its one tool, `flow`, with a flow datom, the same it would give the flow
command. The server sends that input to the Flow Nexus inside a FromFlowId
that carries the thread's FlowId, and returns the answer as a datom.
flow-meta MCP, the binary `flow-meta-mcp`, does the same for the meta Signal,
with its one tool `flow_meta`.

The tool's one argument is `request`, the datom. The sender is never written
by the thread.

## The FlowId

| harness | how the server knows its thread |
|---|---|
| Claude | `CLAUDE_CODE_SESSION_ID`, set on the server when Claude starts it |
| Codex | `_meta.threadId`, stamped on every call |

The server shortens that identifier to the FlowId, as the harness
repository's flow-id helper mints it: the identifier's dashes are removed and
six characters taken, from the start for Claude and from character 23 for
Codex. The full identifier goes no further than the server. A call naming no
thread is refused, and nothing reaches the Nexus.

## Not yet

How a FromFlowId reaches the Nexus, its socket and greeting, is a design
decision not yet made. Until it is, the server's ingress is `Undecided`: every
well-formed request is answered `Unsent` and nothing is sent.
