+++
title = "Set up your rig with an agent"
description = "Install Hypercolor's user skills, map your PC from its case and wiring, and dial in a reusable spatial layout on the real hardware."
weight = 20
+++

A lighting effect looks connected when it moves through your PC in physical order:
across the bottom fans, up the side, and into the top radiator. Hypercolor's `rig-setup`
skill helps an agent build that map with you. The agent handles device inventory, case
geometry, and layout generation. You supply the wiring facts and watch the LEDs to
confirm the result.

The output includes a reusable rig specification as well as a layout and scene. You can
edit the specification and apply it again when you move a fan or replace a controller.

## Before you start

- **An agent with a terminal** on the computer that runs Hypercolor, such as Claude Code or Codex. The skill runs scripts, so a chat app that only has MCP cannot do this.
- **Python 3.11 or newer.** The scripts need nothing else.
- **Hypercolor running, with your devices connected.** `hypercolor devices list` should show your controllers.

Install the skills:

```bash
hypercolor skill install
```

This needs a Hypercolor newer than 0.13.0. [Skills](@/agents/skills.md#hypercolor-0-13-0-and-older) has the way for older versions.

## Give the agent your build

Start with the case model and a rough description. You do not need to know device IDs
or write layout JSON:

> Use rig-setup to map my PC in Hypercolor. My case is a Lian Li O11D EVO RGB.
> I have three bottom fans, three side fans, a top radiator, and RGB power cables.
> Inspect what is connected, ask about the controller ports, and show me a preview
> before applying the layout. Save the rig files so I can change the build later.

The skill includes an O11D EVO RGB case specification and example rigs for native and
bridged devices. For another case, the agent researches its dimensions and mounting
positions, then creates a case specification. Your port assignments and fan orientation
belong in a separate rig specification, so someone else's wiring is never assumed to
match yours.

## What happens during setup

1. **Inspect hardware and coverage.** The agent reads devices, controller slots, and
   existing layouts. Native drivers come first. If a device needs OpenRGB, the agent
   follows the [fallback setup guide](@/hardware/openrgb-fallback.md). Hardware neither
   stack supports can become a prefilled [support request](@/hardware/unsupported-devices.md).
2. **Describe the wiring.** Answer questions such as which port drives the bottom fans,
   how many fans are chained there, and which end connects to the controller. Detection
   can identify a controller; it cannot see what you plugged into its headers.
3. **Review the preview.** The agent checks your answers against the parts Hypercolor
   knows, then shows you a picture of the layout. Your lights and layouts have not changed yet. If a part of yours was unknown, its description has already been saved for reuse.
   Check that each group sits where you see it through the case glass.
4. **Apply and activate.** The agent tells Hypercolor what hangs on each port, saves the
   layout, and creates a scene. It notes what was there before, so it can go back.
5. **Dial in on the LEDs.** Watch a directional effect and report observations such as
   "the top row runs backwards." The agent adjusts chain order, rotation, or mirroring
   and reapplies. An identify flash separates a mapping problem from a device that is
   not receiving output.

For a hub that runs through OpenRGB, the agent also asks how many LEDs are on each
channel. Such a hub can be found and still show nothing until those counts are set.

## Keep the result

Ask the agent to leave you the case spec, rig spec, generated preview, and exact command
for applying the rig again. To run the generator yourself, write the skill's folder out
and work in it (substitute your saved paths):

```bash
hypercolor skill get rig-setup --output my-skills
cd my-skills/rig-setup
python3 scripts/gen_layout.py plan --case /path/to/case.json \
  --rig /path/to/my-rig.json --out /path/to/rig-output
python3 scripts/gen_layout.py apply --case /path/to/case.json \
  --rig /path/to/my-rig.json --out /path/to/rig-output
```

With Hypercolor 0.13.0 or older, use the
[full folder](@/agents/skills.md#hypercolor-0-13-0-and-older) of that version instead.

The rig spec records which wiring and orientation facts were verified on hardware and
which remain assumptions. Keep those files somewhere you will find them again, outside
the skill's own folder.

## Change it later

Moved a fan, or added a strip? Tell your agent, point it at the saved rig file, and ask it to look at the hardware again, update the file, and apply it. If the lights are right and only the effect is wrong, you want [`hypercolor-control`](@/agents/skills.md) instead, and [Agent workflows](@/agents/workflows.md) shows what to ask.

You can always adjust the layout by hand in [Studio](@/studio/layouts.md). Applying the rig file again replaces those edits, so put lasting changes in the file.
