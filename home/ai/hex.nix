{ inputs, pkgs, ... }:

{
  imports = [ inputs.hex.homeManagerModules.default ];

  programs.hex = {
    package = pkgs.unstable.anomaly-hex;
    enable = true;
    autostart = true;
    # QMK/RMK Hyper is Ctrl+Alt+Shift+Super; Linux needs a non-modifier key too.
    shortcut = "control+option+shift+command+space";
    settings = {
      gnome_keyboard_shortcuts = true;
      "capture.enabled" = true;
      "capture.hotkey" = "control+option+shift+command+a";
      paste_last_hotkey = "control+option+shift+command+v";
      "labs.gnome_annotate" = true;
      "meetings.enabled" = true;
      "labs.gnome_meeting_capsules" = true;
      "labs.annotate_agent_install" = true;
      "labs.annotate_agent_tools" = true;
      paste_with_shift = true;
      "meetings.summaries" = "opencode";
      "labs.modes_editor" = true;
      "dictation_processing.default_mode" = {
        name = "Global";
        post_processing = {
          enabled = true;
          prompt = "Rewrite the transcript into clear, natural text while preserving the speaker's intended meaning.";
          deadline_seconds = 30;
        };
      };
      "capture.routing" = {
        autoSend = "rules";
        sendCaptures = true;
        smartRouting = true;
        delivery = "steer";
      };
    };
  };
}
