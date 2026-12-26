{ pkgs, src }:
let
  runnerTarget = pkgs.lib.toUpper (builtins.replaceStrings [ "-" ] [ "_" ]
    pkgs.pkgsStatic.stdenv.hostPlatform.rust.rustcTarget);
  workspace = import ./rust-workspace-source.nix {
    inherit pkgs src;
    members = [
      "reverie-worker-client-entry" "reverie-agent-cli" "reverie-office-cli" "reverie-http"
      "reverie-contracts" "reverie-core" "reverie-time-zone"
    ];
  };
in pkgs.pkgsStatic.rustPlatform.buildRustPackage {
  pname = "reverie-worker-client-entry";
  version = "0.1.0";
  src = workspace.source;
  cargoLock.lockFile = workspace.lockFile;
  cargoBuildFlags = [ "-p" "reverie-worker-client-entry" ];
  cargoTestFlags = [ "-p" "reverie-worker-client-entry" "-p" "reverie-agent-cli" ];
  doCheck = true;
  # Give the compiled tests a private root owned by their sandbox UID. Nix
  # can present its outer root as an unmapped user, which custody rejects.
  preCheck = ''
    fixtureRoot=$(mktemp -d "$NIX_BUILD_TOP/credential-root.XXXXXX")
    fixtureData=$(mktemp -d "$NIX_BUILD_TOP/credential-fixtures.XXXXXX")
    mkdir "$fixtureRoot"/{nix,bin,fixture,proc,dev}
    mkdir -p "$fixtureRoot$NIX_BUILD_TOP"
    export CARGO_TARGET_${runnerTarget}_RUNNER="${pkgs.bubblewrap}/bin/bwrap \
      --unshare-user --uid 0 --gid 0 --cap-drop ALL \
      --ro-bind $fixtureRoot / --ro-bind /nix /nix \
      --ro-bind ${pkgs.bash}/bin /bin --bind $NIX_BUILD_TOP $NIX_BUILD_TOP \
      --bind $fixtureData /fixture --proc /proc --dev /dev \
      --chdir $PWD --setenv TMPDIR /fixture"
  '';
  meta = {
    description = "Static fixed-purpose worker client entry";
    license = pkgs.lib.licenses.asl20;
    platforms = pkgs.lib.platforms.linux;
  };
}
