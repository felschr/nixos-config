{ ... }:

{
  # running binaries for other architectures (e.g. nixpkgs-review for
  # non-native systems)
  boot.binfmt.emulatedSystems = [
    "aarch64-linux"
    "riscv64-linux"
    "wasm64-wasip1"
    "wasm32-wasip1"
  ];
}
