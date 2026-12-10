{
  pkgs,
  lib,
  inputs,
  config,
  ...
}:

let
  inherit (pkgs.stdenv.hostPlatform) system;
  skillSources = {
    agent-browser = pkgs.fetchFromGitHub {
      owner = "vercel-labs";
      repo = "agent-browser";
      rev = "f5457eab66a1f086deb6a0052bad0df7003a9b96";
      hash = "sha256-S/GW3l08GiQftwWmQGUVG5C1mLmGs/nW9Lz7sB4D82E=";
    };
    anthropic-skills = pkgs.fetchFromGitHub {
      owner = "anthropics";
      repo = "skills";
      rev = "c82f95bc9d46711013adb11f692bcd915f559ce0";
      hash = "sha256-nRGOpLtU+chTbXIm5j9nKTLWFhGz4I16NF3f0GAZibU=";
    };
    atvari-skills = pkgs.fetchFromGitHub {
      owner = "atvari-eu";
      repo = "skills";
      rev = "f3b6fb006855d1c260558e44c93d5eb94f8ee8ac";
      hash = "sha256-C0pvnLpU394IsCjj+rhjbLO79xEDR+KcbAkXaHcPjAw=";
    };
    nix-skills = pkgs.fetchFromGitHub {
      owner = "atvari-eu";
      repo = "nix-skills";
      rev = "9b71335b97153ae4065622b9e0b814146f7860f6";
      hash = "sha256-YOIx0ZOxdoWVG8/utffZ7BGivQ5ZGOlbmlURXWCJD6M=";
    };
    ponytail = pkgs.fetchFromGitHub {
      owner = "dietrichgebert";
      repo = "ponytail";
      rev = "ebd8654c2c627f721eb8f9c0d1bd4090a29f9e10";
      hash = "sha256-5m6JW3U6EMYUg4YVLh7nRRTWGY3shrFQ0wK0bediVFc=";
    };
    web-quality-skills = pkgs.fetchFromGitHub {
      owner = "addyosmani";
      repo = "web-quality-skills";
      rev = "afa8da942115f2961fdbfa80807ea0b232ff6c00";
      hash = "sha256-RW+30OFUYxNO/SqPJ/bmwAn965GOoxjeuKBMFBtESHE=";
    };
    # typesafe-skills: TypeSafe AI skills for building with System One/Jev
    typesafe-skills = pkgs.fetchFromGitHub {
      owner = "typesafe-ai";
      repo = "skills";
      rev = "302eea662c54bca6730873fe245bec1d69ebc23d";
      hash = "sha256-aQ7HheEFLarcil4jYIKn/FUIVOnw1JCoh0dYXZHTJ0E=";
    };
  };

  # omp extensions for ~/.omp/agent/extensions/; omp rewrites legacy imports onto host-bundled copies
  ompExtensions = {
    # pi-think-panel: live reasoning panel above the editor
    pi-think-panel = pkgs.fetchFromGitHub {
      owner = "fan56";
      repo = "pi-think-panel";
      rev = "1d52902d9b885cf29925baa49556c642adba10fe"; # v0.3.3
      hash = "sha256-oWgJxhrVLMJOKmwq+xjBGV3s6QPZwtkwROy/r0xhp9g=";
    };
  };

  # Vendored as whole directories so their package.json manifest resolves the entry
  ompExtensionPackages = {
    # pi-background-run: background-job panel + /bgstatus, /bgtail, /bgkill, /bgclean + bgrun agent tools
    pi-background-run = pkgs.fetchFromGitHub {
      owner = "stablekernel";
      repo = "pi-background-run";
      rev = "9350fae696c3306ce5a88f8d67cb03a04cf13a70"; # v0.8.0
      hash = "sha256-95DMkHfYRqKEW1FC4fKk3SRLMhQ9O6NSz3mFuopVr6Y=";
    };
  };

  # omp extension skills, planted into omp's user-level skills root
  ompExtensionSkills = lib.genAttrs [
    "run-bg"
    "digest-config"
  ] (name: "${ompExtensionPackages.pi-background-run}/skills/${name}");

  skills = {
    # agent-browser = "${skillSources.agent-browser}/skills/agent-browser";
    atvari-copyright = "${skillSources.atvari-skills}/skills/atvari-copyright";
    ci-agents = "${skillSources.atvari-skills}/skills/ci-agents";
    conventional-commits = "${skillSources.atvari-skills}/skills/conventional-commits";
    find-skills = "${skillSources.nix-skills}/skills/find-skills";
    nix-flake = "${skillSources.nix-skills}/skills/nix-flake";
    nix-hash = "${skillSources.nix-skills}/skills/nix-hash";
    nix-init = "${skillSources.nix-skills}/skills/nix-init";
    pdf = "${skillSources.anthropic-skills}/skills/pdf";
    ponytail = "${skillSources.ponytail}/skills/ponytail";
    seo = "${skillSources.web-quality-skills}/skills/seo";
    skill-creator = "${skillSources.anthropic-skills}/skills/skill-creator";
    auto-system-one = "${skillSources.atvari-skills}/skills/auto-system-one";
    system-one = "${skillSources.atvari-skills}/skills/system-one";
    terranix = "${skillSources.nix-skills}/skills/terranix";
    typesafe-ai = "${skillSources.typesafe-skills}/skills/typesafe-ai";
    hex-personal-commands = "${inputs.hex.outPath}/skills/hex-personal-commands";
  };

  # opencode (plugin) and omp (TypeSafeJudge) integrate jev natively, so only
  # claude and goose load the skills
  jevSkills = [
    "system-one"
    "auto-system-one"
  ];

  # Shared ~ root (goose & omp), without the jev skills
  agentSkills = builtins.removeAttrs skills jevSkills;

  # jev — System One endpoint client; key read from opencode's auth store at call
  # time. Consumed by agents that load the system-one skill (claude, goose).
  jevCli = pkgs.writeShellScriptBin "jev" ''
    set -euo pipefail

    model="''${JEV_MODEL:-opencode-go/jev-1.14}"
    auth="''${OPENCODE_AUTH:-$HOME/.local/share/opencode/auth.json}"

    if [ ! -f "$auth" ]; then
      echo "jev: auth file not found: $auth (connect once via /connect)" >&2
      exit 1
    fi
    key="$(jq -r '.opencode.key // empty' "$auth")"
    if [ -z "$key" ]; then
      echo "jev: no OpenCode Console key in $auth (run /connect once)" >&2
      exit 1
    fi

    response="$(jq -c --arg m "$model" '.model //= $m' |
      curl -sS --max-time 60 \
        -H "Authorization: Bearer $key" \
        -H 'Content-Type: application/json' \
        --data-binary @- \
        https://opencode.ai/inference/systemone/v1/systemone)"

    if echo "$response" | jq -e '.error' >/dev/null 2>&1; then
      echo "$response" | jq -r '"jev upstream error: \(.error.message // .error.type // "unknown")"' >&2
      exit 1
    fi
    if echo "$response" | jq -e '.answers | type == "object"' >/dev/null 2>&1; then
      echo "$response" | jq '{answers, usage}'
    else
      echo "$response" >&2
      echo "jev: malformed System One response" >&2
      exit 1
    fi
  '';
in
let
  # opencode permission entry shorthand: (perm "shell" "git push *" "ask")
  perm = action: resource: effect: { inherit action resource effect; };
  # ... with operator context for the system-one effect
  permCtx =
    action: resource: effect: context:
    (perm action resource effect) // { inherit context; };
  # ... with a once-per-session agent-context hint
  permHint =
    action: resource: effect: hint:
    (perm action resource effect) // { inherit hint; };

  llmAgents = inputs.llm-agents.packages.${system};
  # nono — agent sandbox; version tracks the llm-agents pin
  nono = llmAgents.nono;

  # zj-radar only recognizes an exact AGENT_NAMES match, and llm-agents ships
  # this as `opencode2`, so the pane would get a duplicate command row.
  opencodeBin = pkgs.runCommandLocal "opencode-renamed" { } ''
    mkdir -p $out/bin
    ln -s ${llmAgents.opencode2}/bin/opencode2 $out/bin/opencode
  '';

  # mkNono <outName> <profile> <exe> <extra>: run <exe> (a store path from the
  # llm-agents pin — pinned by this flake, not the host PATH) under <profile>,
  # a pack profile name or a profile file path, with cwd granted; leading
  # --nono-* arguments pass through to nono.
  # Every wrapper grants /dev/ptmx (--allow-file): in-agent terminals and
  # interactive shell commands allocate ptys, and nono grants /dev/pts by
  # default but never the multiplexer device (openpty() fails EPERM without it).
  mkNono =
    outName: profile: exe: extra:
    pkgs.writeShellScriptBin outName ''
      nono_flags="--allow-cwd --allow-file /dev/ptmx"
      while [ "$#" -gt 0 ]; do
        case "$1" in
          --nono-*) nono_flags="''${nono_flags} --''${1#--nono-}"; shift ;;
          *) break ;;
        esac
      done
      # git cannot reach the signing key inside the sandbox (~/.ssh is hidden),
      # so a signed commit fails closed. Default commits and tags to unsigned;
      # these act like `git -c`, so an explicit `git commit -S` still signs.
      export GIT_CONFIG_COUNT=2
      export GIT_CONFIG_KEY_0=commit.gpgsign GIT_CONFIG_VALUE_0=false
      export GIT_CONFIG_KEY_1=tag.gpgsign GIT_CONFIG_VALUE_1=false
      exec ${nono}/bin/nono run $nono_flags --profile ${profile} ${
        lib.concatStringsSep " " (
          [
            "--"
            exe
          ]
          ++ extra
        )
      } "$@"
    '';

  # Every command attaches to the proxy instead of spawning a private server:
  # one server process per workspace avoids a session being owned by two
  # processes at once. systemctl is checked before nono because the sandbox
  # cannot reach the user bus, and without the check a missing service would
  # make the CLI spawn its own serve process and overwrite the registration.
  opencode =
    pkgs.writeShellScriptBin "opencode" ''
      if ! systemctl --user is-active --quiet opencode-proxy; then
        echo "opencode: opencode-proxy is not running; start it with: systemctl --user start opencode-proxy" >&2
        exit 1
      fi
      nono_flags="--allow-cwd --allow-file /dev/ptmx"
      while [ "$#" -gt 0 ]; do
        case "$1" in
          --nono-*) nono_flags="''${nono_flags} --''${1#--nono-}"; shift ;;
          *) break ;;
        esac
      done
      # ~/.ssh is hidden in the sandbox; these act like git -c, so -S still signs.
      export GIT_CONFIG_COUNT=2
      export GIT_CONFIG_KEY_0=commit.gpgsign GIT_CONFIG_VALUE_0=false
      export GIT_CONFIG_KEY_1=tag.gpgsign GIT_CONFIG_VALUE_1=false
      export SQLITE_TMPDIR=/tmp
      exec ${nono}/bin/nono run $nono_flags --profile nolabs-ai/opencode -- ${opencodeBin}/bin/opencode "$@"
    ''
    // {
      # home-manager uses this to pick the OpenCode 2 CLI config format
      version = llmAgents.opencode2.version;
    };

  # Only these directories may host a mobile session. Each gets its own nono
  # sandbox, so widening this list widens the reachable filesystem.
  proxyWorkspaces = [
    "/etc/nixos"
    "/home/felschr/dev"
  ];

  opencodeProxyBin = pkgs.rustPlatform.buildRustPackage {
    pname = "opencode-proxy";
    version = "0.1.0";
    src = ./ai/opencode-proxy;
    cargoLock.lockFile = ./ai/opencode-proxy/Cargo.lock;
    buildInputs = [ pkgs.sqlite ];
  };

  # Fails until tailscaled has an IP so systemd retries; never widens the bind.
  opencodeProxy = pkgs.writeShellScriptBin "opencode-proxy" ''
    if [ "''${1-}" = pair ]; then
      shift
      exec ${opencode}/bin/opencode pair "$@"
    fi
    ip="$(/run/current-system/sw/bin/tailscale ip -4 2>/dev/null || true)"
    if [ -z "$ip" ]; then
      echo "opencode-proxy: no tailnet IPv4 address yet, retrying" >&2
      exit 1
    fi
    export OPENCODE_PROXY_HOST="$ip"
    export OPENCODE_PROXY_OPENCODE="${opencodeBin}/bin/opencode"
    export OPENCODE_PROXY_NONO="${nono}/bin/nono"
    # Workspaces missing on this host are skipped; the first existing one is
    # the default backend's cwd.
    default_dir=""
    allow=""
    for dir in ${lib.concatStringsSep " " (map lib.escapeShellArg proxyWorkspaces)}; do
      if [ -d "$dir" ]; then
        if [ -z "$default_dir" ]; then
          default_dir="$dir"
        fi
        allow="''${allow}''${dir}"$'\n'
      fi
    done
    if [ -z "$default_dir" ]; then
      echo "opencode-proxy: none of the workspaces exist" >&2
      exit 1
    fi
    export OPENCODE_PROXY_DEFAULT_DIR="$default_dir"
    export OPENCODE_PROXY_ALLOW="$allow"
    # SQLite picks /var/tmp by default, which the nono profile cannot write;
    # fork's batch inserts need a temp file there without this.
    export SQLITE_TMPDIR=/tmp
    exec ${opencodeProxyBin}/bin/opencode-proxy
  '';
  claude = mkNono "claude" "nolabs-ai/claude" "${llmAgents.claude-code}/bin/claude" [ ];
  goose = mkNono "goose" "nolabs-ai/goose" "${llmAgents.goose-cli}/bin/goose" [ ];
  omp = mkNono "omp" "nolabs-ai/omp" "${llmAgents.omp}/bin/omp" [ ];

  # nolabs-ai nono pack repo (pack-relative plugin/skill assets; profiles stay
  # registry-managed via `nono pull`). After `nono update <pack>`, bump this
  # pin to the matching release tag.
  nonoPacks = pkgs.fetchFromGitHub {
    owner = "nolabs-ai";
    repo = "nono-packs";
    rev = "a5a61c715a4d4f59062432f181de68a734141721";
    hash = "sha256-skc48Y6jDMKiIUofRqrw/NFHl+RepGhdH6/x2xMWH6Y=";
  };

  # eval-time guard against pack layout drift: every linked pack asset must exist
  packLink =
    target: rel:
    assert builtins.pathExists "${nonoPacks}/${rel}";
    lib.nameValuePair target { source = "${nonoPacks}/${rel}"; };

  # same, for paths another tool also writes (nono links its own omp assets)
  packLinkForce =
    target: rel:
    assert builtins.pathExists "${nonoPacks}/${rel}";
    lib.nameValuePair target {
      source = "${nonoPacks}/${rel}";
      force = true;
    };

  # Personal global rules, tracked once and linked to each agent's user-level
  # rules path. Project-level AGENTS.md/CLAUDE.md still wins where present.
  opencodeAutomationSeeder = pkgs.writeShellScript "opencode-automation-seed" ''
    set -eu
    jq="${pkgs.jq}/bin/jq"
    curl="${pkgs.curl}/bin/curl"
    cat="${pkgs.coreutils}/bin/cat"
    sleep="${pkgs.coreutils}/bin/sleep"
    seq="${pkgs.coreutils}/bin/seq"
    basename="${pkgs.coreutils}/bin/basename"
    mkdir="${pkgs.coreutils}/bin/mkdir"

    state="$HOME/.local/state/opencode/service.json"
    config="$HOME/.config/opencode/service.json"
    [ -f "$state" ] && [ -f "$config" ] || exit 0
    host="$($cat /etc/hostname)"
    url="$($jq -r .url "$state")"
    auth="opencode:$($jq -r .password "$config")"

    for file in "$HOME/.config/opencode/automations"/*.json; do
      [ -f "$file" ] || continue
      owner="$($jq -r '.host // empty' "$file")"
      [ -z "$owner" ] || [ "$owner" = "$host" ] || continue

      name="$($jq -r '.name' "$file")"
      dir="$($jq -r '.directory' "$file")"
      ready=0
      for _ in $($seq 1 30); do
        if "$curl" -fsS -u "$auth" "$url/api/info" >/dev/null 2>&1; then
          ready=1
          break
        fi
        "$sleep" 2
      done
      [ "$ready" = 1 ] || {
        echo "opencode automation seed: proxy did not become ready" >&2
        exit 1
      }

      # Sessions come and go, so never pin one in the repo. Keep the chosen
      # session id in local state and replace it once it disappears.
      session_state="$HOME/.local/state/opencode/automation-sessions"
      session_file="$session_state/$("$basename" "$file" .json)"
      session_id=""
      if [ -f "$session_file" ]; then
        candidate="$("$cat" "$session_file")"
        code="$("$curl" -s -o /dev/null -w '%{http_code}' -u "$auth" "$url/api/session/$candidate")"
        if [ "$code" = 200 ]; then
          session_id="$candidate"
        fi
      fi
      if [ -z "$session_id" ]; then
        session="$("$curl" -fsS -u "$auth" -H 'Content-Type: application/json' \
          -H "x-opencode-directory: $dir" \
          --data-binary "$("$jq" -n --arg dir "$dir" --arg title "$name" \
            '{location:{directory:$dir},title:$title}')" \
          "$url/api/session")"
        session_id="$("$jq" -r .data.id <<<"$session")"
        "$mkdir" -p "$session_state"
        printf '%s\n' "$session_id" > "$session_file"
      fi
      payload="$("$jq" --arg sid "$session_id" \
        'del(.host, .id) | .sessionID = $sid | .action.to = {"session": $sid}' "$file")"
      list="$("$curl" -fsS -u "$auth" "$url/api/experimental/automation")"
      existing="$(printf '%s' "$list" | "$jq" -c \
        --arg name "$name" --arg dir "$dir" \
        '[.data[]? | select(.name == $name and .directory == $dir)] | first // empty')"

      if [ -n "$existing" ]; then
        same="$("$jq" -n --argjson want "$payload" --argjson have "$existing" '
          $want.trigger == $have.trigger
          and $want.action.type == $have.action.type
          and $want.action.prompt == $have.action.prompt
          and (($want.sessionID // null) == ($have.sessionID // null))
          and $want.directory == $have.directory')"
        if [ "$same" = true ]; then
          continue
        fi
        id="$("$jq" -r .id <<<"$existing")"
        "$curl" -fsS -u "$auth" -X DELETE \
          "$url/api/experimental/automation/$id" >/dev/null
      fi

      printf '%s' "$payload" | "$curl" -fsS -u "$auth" \
        -H 'Content-Type: application/json' -H "x-opencode-directory: $dir" \
        --data-binary @- "$url/api/experimental/automation" >/dev/null
    done
  '';

  globalInstructions = ./ai/AGENTS.md;
  globalInstructionPaths = [
    ".agents/AGENTS.md" # generic agent dir, picked up by omp's .agent/.agents scan
    ".config/opencode/AGENTS.md" # opencode; omp reads it via its compat provider
    ".claude/CLAUDE.md" # claude code (opencode's fallback source)
    ".config/goose/.goosehints" # goose
  ];
in
{
  imports = [
    ./modules/goose.nix
    ./modules/omp.nix
    ./ai/hex.nix
  ];

  programs.opencode.enable = true;
  programs.opencode.package = opencode;
  programs.opencode.cli = {
    session.scrollbar = true;
    attention = {
      notifications = true;
      sound = true;
    };
  };
  # settings replaces ~/.config/opencode/opencode.json wholesale; update the plugin by bumping its pin
  programs.opencode.settings = {
    # the binary is Nix-managed; a self-updater would fight the store path
    update = "disable";
    lsp = true;
    worktree.directory = ".worktrees";
    # Nix-linked skills never change, and watching them fails with
    # "watcher backend not supported"
    watcher.ignore = [ "**/.config/opencode/skills/**" ];
    # local llama-server (services/llm.nix); only reachable on hosts that run it.
    # custom provider id avoids OpenCode's vllm discovery, which expects fields
    # llama.cpp does not report; the model must be listed explicitly anyway
    providers.local = {
      name = "Local";
      package = "@opencode/ai/providers/openai-compatible";
      settings.baseURL = "http://127.0.0.1:8080/v1";
      models."ggml-org/gemma-4-E2B-it-GGUF:Q8_0" = {
        name = "Run Gemma 4 E2B";
        capabilities = {
          tools = true;
          input = [ "text" ];
          output = [ "text" ];
        };
        limit.context = 131072;
      };
      models."ggml-org/gemma-4-E4B-it-GGUF:Q8_0" = {
        name = "Run Gemma 4 E4B";
        capabilities = {
          tools = true;
          input = [ "text" ];
          output = [ "text" ];
        };
        limit.context = 131072;
      };
      models."Laya-421M" = {
        name = "Laya 421M";
        type = "decision";
        package = "@opencode/ai/providers/openai-compatible/decisions";
        capabilities = {
          tools = false;
          input = [ "text" ];
          output = [ "text" ];
        };
        limit.context = 8192;
      };
      models."Kev-0.8B" = {
        name = "Kev 0.8B";
        type = "decision";
        package = "@opencode/ai/providers/openai-compatible/decisions";
        capabilities = {
          tools = false;
          input = [ "text" ];
          output = [ "text" ];
        };
        limit.context = 262144;
      };
      models."Kev-4B" = {
        name = "Kev 4B";
        type = "decision";
        package = "@opencode/ai/providers/openai-compatible/decisions";
        capabilities = {
          tools = false;
          input = [ "text" ];
          output = [ "text" ];
        };
        limit.context = 262144;
      };
      models."d1-Omni-2B" = {
        name = "d1 Omni 2B";
        type = "decision";
        package = "@opencode/ai/providers/openai-compatible/decisions";
        capabilities = {
          tools = false;
          input = [
            "text"
            "image"
            "audio"
            "video"
          ];
          output = [ "text" ];
        };
        limit.context = 128000;
      };
      models."LFM3-Omni-2B" = {
        name = "LFM 3 Omni 2B";
        capabilities = {
          tools = true;
          input = [
            "text"
            "image"
            "audio"
          ];
          output = [
            "text"
            "reasoning"
          ];
        };
        limit.context = 128000;
      };
    };
    # primary agents rest on the Auto entry, so jev routes each turn
    agents = {
      build.model = "opencode-decisions/auto";
      plan.model = "opencode-decisions/auto";
    };
    mcp.servers = {
      opentofu = {
        type = "remote";
        url = "https://mcp.opentofu.org/mcp";
        enabled = true;
      };
      munito = {
        # needs an interactive login; fails on every session start until then
        enabled = false;
        type = "remote";
        url = "https://api.munito.ai/mcp/v1";
      };
      # read-only access to Hex dictations and meeting transcripts
      hex = {
        type = "local";
        command = [
          (lib.getExe config.programs.hex.package)
          "mcp"
        ];
        enabled = true;
      };
    };
    plugins = [
      {
        package = "github:atvari-eu/opencode-decisions#3556e31cdbc9d6035c2ab96d15e6325cfd6ebe56";
        options = {
          model = "opencode-go/jev-1.14";
          screen = {
            enabled = true;
            mode = "redact";
            tools = [
              "webfetch"
              "websearch"
              "mcp/*"
            ];
          };
          scrub.enabled = true;
          tools = true;
          commands = true;
          cache = true;
          poolProvider = "opencode-go";
          # review turns route on the review question, never onto Auto's models
          agents.review = {
            criteria = "@review";
            effort.min = "medium";
          };
          doneCheck.auto = true; # completion probe when the session goes idle
          compaction = {
            enabled = true;
            mode = "replace";
            # compact at idle: jev passes are ~free, big prompts are not
            auto.tokens = 200000;
          };
          approvals = {
            # operator-asserted sandbox posture for jev calibration; must be true
            sandbox = "nono (landlock); workspace, /tmp and opencode/npm/claude state dirs writable; all outbound network allowed; runs unprivileged";
            # heuristic approval gates before any jev calls
            gates = {
              secrets = true;
              readonlyBypass = true;
            };
            minConfidence = {
              approve = 0.5;
              refuse = 0.7;
            };
            onGate = "deny";
            onApprove = "allow";
            onRefuse = "deny";
            onNoVerdict = "allow";
            onFail = "ask";
            # the permissions object opts jev-assisted approvals in with plugin
            # defaults (full delegation; bars until /jev-approval-stats calibration);
            # `ask` entries pin must-prompt slices
            permissions = [
              # always allow
              (perm "external_directory" "*" "allow") # safe in nono sandbox
              (perm "shell" "nono why *" "allow")
              (perm "shell" "git commit *" "allow")
              (perm "shell" "bun test *" "allow")
              (perm "shell" "shellcheck *" "allow")
              (perm "shell" "nixfmt *" "allow")
              (perm "shell" "nix fmt *" "allow")
              (perm "shell" "nix search *" "allow")
              (perm "shell" "nix eval *" "allow")
              (perm "shell" "nix flake show *" "allow")
              (perm "shell" "nix doctor *" "allow")
              (perm "shell" "nix why-depends *" "allow")
              (perm "shell" "nix store verify *" "allow")
              (perm "shell" "nix store path-info *" "allow")
              (perm "shell" "nix shell *" "allow")
              # always ask
              (perm "shell" "nixos-rebuild *" "ask")
              (perm "shell" "git push *" "ask")
            ];
          };
        };
      }
    ];
    permissions = [
      (perm "*" "*" "ask")
    ];
  };

  xdg.configFile."opencode/cli.json".force = true;

  # The built-in `/review` in a fresh context. No `$ARGUMENTS` on purpose:
  # without the placeholder the argument is appended as a paragraph, which also
  # reads fine when none is given.
  programs.opencode.commands.review-cold = ''
    ---
    description: review changes [commit|branch|pr] in an isolated subagent, defaults to uncommitted
    agent: review
    subagent: true
    ---
    Review the change indicated below, if any.
  '';

  # Read-only apart from git inspection; questions would stall the caller. The
  # description is what the model picks a subagent by, so it carries the when.
  # toYAML renders a JSON flow mapping; YAML parsers accept that as frontmatter.
  programs.opencode.agents.review = ''
    ---
    ${lib.generators.toYAML { } {
      description = "Cold read of a change - reports findings, never edits. Use before commit or push, especially for a change the caller wrote.";
      mode = "subagent";
      model = "opencode-decisions/auto-review";
      permissions = [
        (perm "*" "*" "deny")
        (perm "read" "*" "allow")
        (perm "glob" "*" "allow")
        (perm "grep" "*" "allow")
        (perm "shell" "git diff*" "allow")
        (perm "shell" "git show*" "allow")
        (perm "shell" "git log*" "allow")
        (perm "shell" "git merge-base*" "allow")
        (perm "shell" "git status*" "allow")
        (perm "shell" "git rev-parse*" "allow")
        (perm "shell" "rg *" "allow")
      ];
    }}
    ---
    You review a change and report defects in it. You do not edit, you do not
    plan the implementation, and you do not ask questions - the caller cannot
    answer them from here.

    Determine the scope yourself. With no other information, review the
    uncommitted working copy: tracked modifications plus untracked files. If the
    caller names a commit, branch or PR, use that - commit means the last
    commit, branch means this branch against its merge base with its upstream,
    else origin/main, pr means the pull request for this branch. Collect the
    diff yourself with git and read the files it touches. Do not ask the caller
    for the diff, and do not ask why the change was made.

    Read the change as if you had never seen the work and had no stake in it. If
    a claim in a comment, commit message or test name does not match the code,
    that mismatch is itself a finding.

    For every finding give:
    - path:line, the narrowest range that shows it
    - severity: blocking (wrong behaviour, data loss, security), should-fix
      (fragile, unclear, untested), or nit (style)
    - what breaks, and for whom
    - the fix, in one or two sentences

    If the change is correct, say so in one line and list what you checked -
    silence is not a verdict. End with either "safe to land" or "needs fixes"
    plus the blocking list.
  '';

  # claude/goose load the jev skills; opencode (plugin) & omp (TypeSafeJudge) integrate jev natively, so they don't.
  programs.opencode.skills = agentSkills // {
    nono-sandbox =
      assert builtins.pathExists "${nonoPacks}/opencode/skills/nono-sandbox";
      "${nonoPacks}/opencode/skills/nono-sandbox";
  };

  programs.claude-code.enable = true;
  programs.claude-code.package = claude;
  programs.claude-code.skills = skills;

  programs.goose.enable = true;
  programs.goose.package = goose;

  programs.omp.enable = true;
  programs.omp.package = omp;

  # OpenCode-flavored look; Ctrl+T hides full thinking
  programs.omp.settings = {
    hideThinkingBlock = false;
    statusLine.compactThinkingLevel = false;

    theme.dark = "anthracite";
    composer.shape = "box";
    statusLine.transparent = true;
    statusLine.separator = "slash";

    # Safety net: omp also scans ~/.agents/skills.
    skills.ignoredSkills = jevSkills;
  };

  systemd.user.services.opencode-proxy = {
    Unit.Description = "OpenCode proxy (workspace sandboxes)";
    Service = {
      ExecStart = "${opencodeProxy}/bin/opencode-proxy";
      Restart = "on-failure";
      RestartSec = 5;
    };
    Install.WantedBy = [ "default.target" ];
  };

  # The JSON files are symlinked on every host; each one's `host` field decides
  # where the API actually creates it. OpenCode stores automations only in its
  # SQLite DB, so there is no config file the proxy could read instead.
  xdg.configFile."opencode/automations/daily-brief.json".source = ./ai/automations/daily-brief.json;

  systemd.user.services.opencode-automation-seed = {
    Unit = {
      Description = "Ensure declarative OpenCode automations";
      After = [ "opencode-proxy.service" ];
      Wants = [ "opencode-proxy.service" ];
    };
    Service = {
      Type = "oneshot";
      ExecStart = "${opencodeAutomationSeeder}";
    };
    Install.WantedBy = [ "default.target" ];
  };

  # OpenCode installs every pinned plugin revision into its own npm tree under
  # ~/.cache/opencode/npm (`git-<repo>-<hash>/<timestamp>/node_modules`, ~300 MB
  # each) and never removes the old ones - bumping the pin below leaks one tree
  # per release. Keep the two newest (the pin in use plus its predecessor, so a
  # rollback does not refetch) and drop the rest on every switch.
  home.activation.pruneOpencodePluginCache = lib.hm.dag.entryAfter [ "writeBoundary" ] ''
    cache="$HOME/.cache/opencode/npm"
    if [ -d "$cache" ]; then
      keep=2
      n=0
      # newest first (dir names are content hashes, so the glob order is not age)
      for dir in $(ls -1dt "$cache"/git-* 2>/dev/null); do
        [ -d "$dir" ] || continue
        n=$((n + 1))
        if [ "$n" -gt "$keep" ]; then
          verboseEcho "Pruning stale opencode plugin cache: $dir"
          run rm -rf "$dir"
        fi
      done
    fi
  '';

  home.packages = [
    inputs.llm-agents.packages.${system}.agentsview
    inputs.llm-agents.packages.${system}.ck
    nono
    jevCli
    pkgs.unstable.llama-cpp-rocm
  ];

  # goose/omp discover ~/.agents/skills; omp also scans its .omp/agent roots (linked below)
  home.file =
    lib.mapAttrs' (
      name: src: (lib.nameValuePair (".agents/skills/${name}") ({ source = src; }))
    ) agentSkills
    // lib.mapAttrs' (
      name: src:
      lib.nameValuePair ".omp/agent/extensions/${name}.ts" {
        source = "${src}/extensions/${name}.ts";
      }
    ) ompExtensions
    // lib.mapAttrs' (
      name: src:
      lib.nameValuePair ".omp/agent/extensions/${name}" {
        source = src;
        recursive = true;
      }
    ) ompExtensionPackages
    // lib.mapAttrs' (
      name: src:
      lib.nameValuePair ".omp/agent/skills/${name}" {
        source = src;
      }
    ) ompExtensionSkills
    // lib.listToAttrs [
      (packLink ".agents/plugins/nono" "goose")
      # nono links these itself; force so activation replaces real files too
      (packLinkForce ".config/opencode/plugins/nono-sandbox.ts" "opencode/plugin/nono-sandbox.ts")
      (packLinkForce ".omp/agent/extensions/nono-sandbox" "omp/extensions/nono-sandbox")
      (packLinkForce ".omp/agent/skills/nono-sandbox" "omp/skills/nono-sandbox")
    ]
    // lib.genAttrs globalInstructionPaths (_: {
      source = globalInstructions;
    });
}
