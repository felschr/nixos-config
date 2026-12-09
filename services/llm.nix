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
  laya421MQ8Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/Laya-GGUF/resolve/main/Laya-Q8_0.gguf";
    hash = "sha256-rGpR/Xp5B7yd1h6F9+a5ifV6Y14iMqjwNF9cUcpss+o=";
  };
  kev08BQ8Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/Kev-0.8B-GGUF/resolve/main/Kev-0.8B-Q8_0.gguf";
    hash = "sha256-JyePNOsyc7zupMBT3FDdYaUWHaIacYxKrN+P1YMHcdA=";
  };
  kev4BQ8Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/Kev-4B-GGUF/resolve/main/Kev-4B-Q8_0.gguf";
    hash = "sha256-fC6+2QVgUiwoATidtIKsHcTDbYKPIB9gdMHWDkM5SNo=";
  };
  d1Omni2BQ8Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/d1-Omni-2B-GGUF/resolve/main/d1-Omni-2B-Q8_0.gguf";
    hash = "sha256-I7fF6M79D3AwjaVeqN+i1i4Yna4BbLgbsQhBOfbcqnI=";
  };
  d1Omni2BQ8Mmproj = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/d1-Omni-2B-GGUF/resolve/main/mmproj-d1-Omni-2B-Q8_0.gguf";
    hash = "sha256-3Ay0UiJspS0ENRq4BVrY0pkSbH5oFWsv5lHJ+92pqzA=";
  };
  lfm3Omni2BQ8Model = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/LFM3-Omni-2B-GGUF/resolve/main/LFM3-Omni-2B-Q8_0.gguf";
    hash = "sha256-QNJ7E+UAljRo8f0QmYY0ZKSl6PRoLpNPm+i1RkG4wMc=";
  };
  lfm3Omni2BQ8Mmproj = pkgs.fetchurl {
    url = "https://huggingface.co/ggml-org/LFM3-Omni-2B-GGUF/resolve/main/mmproj-LFM3-Omni-2B-Q8_0.gguf";
    hash = "sha256-J5+zEQrMbCCHYBb5JIcAbZVQf8ywaZsO8irhnMQXx54=";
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

        [LFM3-Omni-2B]
        model = ${lfm3Omni2BQ8Model}
        mmproj = ${lfm3Omni2BQ8Mmproj}
        load-on-startup = false
        ctx-size = 128000

        ; decision models; llama.cpp exposes them via /v1/systemone
        [Laya-421M]
        model = ${laya421MQ8Model}
        load-on-startup = false
        ctx-size = 8192

        [Kev-0.8B]
        model = ${kev08BQ8Model}
        load-on-startup = false
        ctx-size = 262144

        [Kev-4B]
        model = ${kev4BQ8Model}
        load-on-startup = false
        ctx-size = 262144

        ; the whole d1-omni prompt (state + up to 16 questions) is scored in one batch
        [d1-Omni-2B]
        model = ${d1Omni2BQ8Model}
        mmproj = ${d1Omni2BQ8Mmproj}
        load-on-startup = false
        ctx-size = 128000
        batch-size = 128000
        ubatch-size = 128000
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
