{
  config,
  inputs,
  pkgs,
  lib,
  ...
}:
let
  gemma4E2BQ8Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/gemma-4-E2B-it-GGUF/resolve/main/gemma-4-E2B-it-Q8_0.gguf";
    hash = "sha256-w21ea+DZESTYuZX1rU4asNMH9tlc3QgwiCA1Db2WrRU=";
  };
  gemma4E4BQ8Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/gemma-4-E4B-it-GGUF/resolve/main/gemma-4-E4B-it-Q8_0.gguf";
    hash = "sha256-SQCOfMftrfFUyHSJBKie6G62kF0iCqxWj2t7kspqoMY=";
  };
  inklingMiniIQ4Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/Inkling-2-Mini-GGUF/resolve/main/Inkling-2-Mini-IQ4_NL.gguf";
    hash = "sha256-y98/qdxQpBJJd5gPN9pPH6dksM/oANJ1zUPSbOKoGvQ=";
  };
in
{
  disabledModules = [
    "services/misc/ollama.nix"
    "services/misc/open-webui.nix"
    "services/misc/llama-cpp.nix"
  ];

  imports = [
    "${inputs.nixpkgs-unstable}/nixos/modules/services/misc/ollama.nix"
    "${inputs.nixpkgs-unstable}/nixos/modules/services/misc/open-webui.nix"
    "${inputs.nixpkgs-unstable}/nixos/modules/services/misc/llama-cpp.nix"
  ];

  services.ollama = {
    enable = true;
    package = lib.mkDefault pkgs.unstable.ollama-vulkan;
    host = "0.0.0.0";
  };

  services.llama-cpp = {
    enable = true;
    package = lib.mkDefault pkgs.unstable.llama-cpp-vulkan;
    settings = {
      host = "0.0.0.0";
      port = 8080;
      # router mode loads the model on the first request; sleep-idle-seconds unloads it again
      "sleep-idle-seconds" = 600;
      "models-preset" = pkgs.writeText "llama-cpp-models.ini" ''
        version = 1

        ; llama.cpp's auto-fit otherwise shrank E2B to 4096 at load time
        [ggml-org/gemma-4-E2B-it-GGUF:Q8_0]
        model = ${gemma4E2BQ8Model}
        load-on-startup = false
        ctx-size = 131072

        [ggml-org/gemma-4-E4B-it-GGUF:Q8_0]
        model = ${gemma4E4BQ8Model}
        load-on-startup = false
        ctx-size = 131072

        [Inkling-2-Mini-IQ4_NL]
        model = ${inklingMiniIQ4Model}
        load-on-startup = false
      '';
    };
  };

  services.open-webui = {
    # enable = true;
    package = pkgs.unstable.open-webui;
    host = "0.0.0.0";
    port = 11111;
    environment = {
      WEBUI_AUTH = "False";
      OLLAMA_API_BASE_URL = "http://127.0.0.1:${toString config.services.ollama.port}";
    };
  };
}
