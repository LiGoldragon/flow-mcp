{
  description = "flow-mcp: the Flow Nexus's flow and flow-meta requests as MCP tools.";

  # The base that holds the running NEXT Nexus's contracts (u8a9-down).
  inputs.base.url = "github:LiGoldragon/build-base/3cf98f3f532a4529547012a12c16d284070790a7";

  # Cargo.nix is generated from Cargo.lock by the build base's crate2nix and
  # committed:  nix run github:LiGoldragon/build-base#crate2nix -- generate
  outputs = { self, base }: base.lib.workspaceOutputs { cargoNix = ./Cargo.nix; };
}
