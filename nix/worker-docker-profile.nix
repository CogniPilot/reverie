{ pkgs, src ? ../. }:
let
  producer = import ./policy-artifacts.nix { inherit pkgs src; };
  upstream = pkgs.fetchurl {
    url = "https://raw.githubusercontent.com/moby/profiles/6fe7deb1b9fb7c0397a4593480d7d22b9ee8caef/seccomp/default.json";
    hash = "sha256-ZBa0d3B4WkGsWQc83HfZ/phRffJ5ncg+8gfmIt4wU/Y=";
  };
in pkgs.runCommand "reverie-worker-docker-seccomp.json" {
  nativeBuildInputs = [ producer ];
  # The pinned Docker default itself, for a profile that must not carry the namespace rule added below.
  passthru = { inherit upstream; };
} ''
  reverie-policy-artifacts --base-profile ${upstream} --docker-profile-output "$out"
''
