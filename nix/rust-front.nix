# The front every `reverie web` runs behind: the package's launcher names this binary.
{ pkgs, src }:
let
  workspace = import ./rust-workspace-source.nix {
    inherit pkgs src;
    members = [
      "reverie-core" "reverie-contracts" "reverie-diagnostics" "reverie-front"
      "reverie-owner-sessions" "reverie-store" "reverie-host" "reverie-worker-client"
      "reverie-http" "reverie-python-regex"
    ];
    vendors = [ "rustpython-sre-engine" "rustpython-wtf8" ];
  };
  # Viewer evidence verifies the complete ancestry of a file within a store package.
  manifestPath = "share/reverie/docker-viewer-executables.json";
  dockerViewerExecutables = pkgs.writeTextDir manifestPath
    (builtins.toJSON (import ./docker-viewer-executables.nix { inherit pkgs; }));
in
pkgs.rustPlatform.buildRustPackage {
  # Packaging alone selects the Docker viewer executable manifest the terminal owner reads
  # (`reverie_host::docker_viewer_evidence`); the console package installs the same file.
  REVERIE_FIXED_DOCKER_VIEWER_MANIFEST = "${dockerViewerExecutables}/${manifestPath}";
  pname = "reverie-front";
  version = "0.1.0";
  src = workspace.source;
  cargoLock.lockFile = workspace.lockFile;
  cargoBuildFlags = [ "-p" "reverie-front" "--bin" "reverie-front" ];
  # Keep the unwinding test harness in a separate target profile from the aborting release build.
  checkType = "debug";
  nativeCheckInputs = [ pkgs.tmux pkgs.procps ];
  cargoTestFlags = [ "-p" "reverie-front" ];
  postInstall = (import ./project-license-files.nix { inherit src; destination = "$out/share/licenses/reverie-front"; }) + ''
    install -Dm644 -t "$out/share/licenses/reverie-front" crates/reverie-front/licenses/*.txt
    install -Dm644 -t "$out/share/doc/reverie-front" \
      crates/reverie-contracts/licenses/ICU4X-LICENSE.txt \
      crates/reverie-contracts/licenses/ICU4X-UTF16-LICENSE-MIT.txt
  '';
  doCheck = true;
  meta = {
    description = "Native listener and child supervisor for the Reverie console";
    mainProgram = "reverie-front";
    license = pkgs.lib.licenses.asl20;
    platforms = pkgs.lib.platforms.linux;
  };
}
