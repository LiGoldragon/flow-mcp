{
  description = "flow-mcp: the Flow Nexus's flow and flow-meta requests as MCP tools.";

  # The build base Flow 0.78.5 (flow 1418e62c) builds with.
  inputs.base.url = "git+https://github.com/LiGoldragon/build-base.git?ref=refs/heads/candidate/build-base-flow-meta-0.110.0-50d4e65&rev=50d4e65a44c9de78325a00d5fd45b2639e14e7f9";

  # Cargo.nix is generated from Cargo.lock by the build base's crate2nix and
  # committed:  nix run github:LiGoldragon/build-base#crate2nix -- generate
  outputs = { self, base }: base.lib.workspaceOutputs { cargoNix = ./Cargo.nix; };
}
