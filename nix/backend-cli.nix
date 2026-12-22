{ pkgs, src }:
let
  workspace = import ./rust-workspace-source.nix {
    inherit pkgs src;
    members = [
      "reverie-backend-cli" "reverie-contracts" "reverie-core" "reverie-diagnostics"
      "reverie-host" "reverie-http" "reverie-python-regex" "reverie-store" "reverie-worker-client"
      "reverie-time-zone"
      "reverie-office-cli" "reverie-owner-sessions" "reverie-agent-cli"
    ];
    vendors = [ "rustpython-sre-engine" "rustpython-wtf8" ];
  };
in
pkgs.rustPlatform.buildRustPackage {
  pname = "reverie-backend-cli";
  version = "0.1.0";
  src = workspace.source;
  cargoLock.lockFile = workspace.lockFile;
  cargoBuildFlags = [ "-p" "reverie-backend-cli" "-p" "reverie-owner-sessions" "--features" "reverie-owner-sessions/node-addon" ];
  cargoTestFlags = [ "-p" "reverie-backend-cli" "-p" "reverie-owner-sessions" ];
  postInstall = ''
    module=target/${pkgs.stdenv.hostPlatform.rust.rustcTarget}/release/libreverie_owner_sessions.so
    install -Dm755 "$module" "$out/lib/owner-sessions.node"
    install -Dm644 -t "$out/share/doc/reverie-backend-cli" \
      crates/reverie-contracts/licenses/ICU4X-LICENSE.txt \
      crates/reverie-contracts/licenses/ICU4X-UTF16-LICENSE-MIT.txt
  '';
  env.REVERIE_FIXED_BACKEND_CURL = "${pkgs.curl}/bin/curl";
  disallowedRequisites = [ pkgs.python3 ];
  doCheck = true;
  meta = {
    description = "Launch the harness and model selected by the current Reverie session";
    mainProgram = "reverie-backend";
    license = pkgs.lib.licenses.asl20;
    platforms = pkgs.lib.platforms.linux;
  };
}
