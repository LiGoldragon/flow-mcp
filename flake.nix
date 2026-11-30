{
  description = "flow-mcp: the Flow Nexus's flow and flow-meta requests as MCP tools.";

  inputs.base.url = "github:LiGoldragon/build-base";

  # Cargo.nix is generated from Cargo.lock by the build base's crate2nix and
  # committed:  nix run github:LiGoldragon/build-base#crate2nix -- generate
  outputs = { self, base }: base.lib.workspaceOutputs { cargoNix = ./Cargo.nix; };
}
