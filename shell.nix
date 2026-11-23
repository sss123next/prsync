# Legacy nix-shell support (uses flake under the hood)
# Usage: nix-shell
# For nix develop (preferred): nix develop
{ system ? builtins.currentSystem }:
let
  flake = builtins.getFlake (toString ./.);
in
flake.devShells.${system}.default
