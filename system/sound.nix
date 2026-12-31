{
  config,
  lib,
  pkgs,
  ...
}:

{
  security.rtkit.enable = true;
  services.pulseaudio.enable = false;
  services.pipewire = {
    enable = true;
    alsa.enable = true;
    alsa.support32Bit = true;
    pulse.enable = true;
    jack.enable = true;
  };

  services.pipewire.wireplumber.extraConfig = {
    "monitor.bluez.properties" = {
      "bluez5.enable-sbc-xq" = true;
      "bluez5.enable-msbc" = true;
      "bluez5.enable-hw-volume" = true;
      "bluez5.roles" = [
        "a2dp_sink"
        "a2dp_source"
        "bap_sink"
        "bap_source"
        "hsp_hs"
        "hsp_ag"
        "hfp_hf"
        "hfp_ag"
      ];
      # aptX HD causes problems with Sonos Ace
      "bluez5.codecs" = [
        "sbc"
        "sbc_xq"
        "aac"
        "ldac"
        "aptx"
        "aptx_ll"
        "aptx_ll_duplex"
        "lc3"
        "lc3plus_h3"
      ];
    };
    "99-prefer-headphones" = {
      "wireplumber.components" = [
        {
          name = "default-nodes/prefer-headphones.lua";
          type = "script/lua";
          provides = "hooks.default-nodes.prefer-headphones";
        }
      ];
      "wireplumber.profiles" = {
        main = {
          "hooks.default-nodes.prefer-headphones" = "required";
        };
      };
    };
  };

  services.pipewire.wireplumber.configPackages = [
    (pkgs.writeTextDir "share/wireplumber/wireplumber.conf.d/50-headphones.conf" ''
      monitor.bluez.rules = [
        {
          matches = [
            { "api.bluez5.address" = "80:4A:F2:05:C6:44"; } # Sonos Ace
            { "api.bluez5.address" = "54:2A:43:25:6B:76"; } # AirPods
          ]
          actions = {
            update-props = {
              bluez5.auto-connect = [ "a2dp_sink" ]
            }
          }
        }
      ]
    '')
  ];

  services.pipewire.wireplumber.extraScripts = {
    "default-nodes/prefer-headphones.lua" = ''
      -- Prefer the Bluetooth headphones as default sink whenever connected.
      -- Higher than find-selected-default-node (30000 + priority.session) and
      -- find-stored-default-node (20001 - i), so a remembered default does not
      -- keep an older device selected.
      local preferred = {
        ["80:4A:F2:05:C6:44"] = 40000, -- Sonos Ace
        ["54:2A:43:25:6B:76"] = 39000, -- AirPods
      }

      SimpleEventHook {
        name = "default-nodes/prefer-headphones",
        after = {
          "default-nodes/find-selected-default-node",
          "default-nodes/find-stored-default-node",
          "default-nodes/find-best-default-node",
        },
        before = "default-nodes/apply-default-node",
        interests = {
          EventInterest {
            Constraint { "event.type", "=", "select-default-node" },
          },
        },
        execute = function (event)
          if event:get_properties () ["default-node.type"] ~= "audio.sink" then
            return
          end
          local available = event:get_data ("available-nodes")
          if not available then
            return
          end
          local best_prio = event:get_data ("selected-node-priority") or 0
          local best_node
          for _, node_props in ipairs (available:parse ()) do
            local prio = preferred [node_props ["api.bluez5.address"]]
            if prio and node_props ["media.class"] == "Audio/Sink" and prio > best_prio then
              best_prio = prio
              best_node = node_props ["node.name"]
            end
          end
          if best_node then
            event:set_data ("selected-node-priority", best_prio)
            event:set_data ("selected-node", best_node)
          end
        end,
      }:register ()
    '';
  };
}
