# Separately pinned writer of the pool's cpu.max only. Never replaces a deployed anchor image.
{ pkgs, src }:
let helper = import ./docker-resource-helper.nix { inherit pkgs src; };
in import ./docker-resource-helper-image.nix {
  inherit pkgs helper;
  poolCpuMax = true;
}
