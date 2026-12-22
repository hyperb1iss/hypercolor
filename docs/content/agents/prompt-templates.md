+++
title = "Prompts"
description = "Hypercolor's ready-made MCP prompts for a mood, a fault, an automation, or OpenRGB: what to type, what to fill in, and what the assistant then does."
weight = 50
template = "page.html"
+++

A prompt is a request that Hypercolor has already written well. You pick it from your client's menu, fill in a blank or two, and the assistant gets instructions that lead it through the job in a sensible order. They come with the [MCP server](@/agents/mcp-setup.md), so there is nothing to install.

You never need one. "Make the desk cozy" works just as well, above all when the [skills](@/agents/skills.md) are installed. Prompts help most with an assistant that has only MCP.

## Where to find them

| Client | How |
|---|---|
| Claude Code | Type `/hypercolor` and choose from the list. The full form is `/mcp__hypercolor__mood_lighting` |
| Others that support prompts, such as Zed | The client's prompt or slash command menu |

Some clients have no menu for prompts. Ask for the same thing in your own words there.

## mood_lighting

Picks one effect for a mood and tunes it.

| Argument | | |
|---|---|---|
| `mood` | optional | Such as `relaxing evening` or `deep focus`. Left out, it goes for "a cozy vibe" and does not ask |
| `audio_reactive` | optional | `yes` for effects that react to sound only, `no` for none, `auto` to let the assistant judge |

The assistant looks at your state, devices, and catalog, applies one effect, adjusts its controls, and tells you what it chose. If you name a zone in the mood, such as `calm at the desk`, it can keep to that zone. Otherwise the effect goes to the primary zone, and a paused rig starts again.

It replaces what is showing. If you may want that back, [save it first](@/agents/workflows.md#put-it-back).

## troubleshoot

Finds out why something is wrong.

| Argument | | |
|---|---|---|
| `issue` | required | What you see, such as `the strip behind the monitor is dark` or `everything stutters` |

The assistant reads the state and the devices, runs `diagnose`, and explains the cause with steps to fix it. Steps outside Hypercolor, such as replugging a device, it leaves to you. The [troubleshooting guide](@/troubleshooting/_index.md) covers the same ground for people.

## setup_automation

Prepares a scene that something else can switch on, without changing your lights.

| Argument | | |
|---|---|---|
| `description` | optional | Such as `dim lights at 10pm` or `warm colors at sunset` |

The assistant looks at the zones you mean, shows you a preview of the look, and saves it as a locked scene. If you want what is playing now, it saves that. **It does not schedule anything.** Hypercolor has no timer and no triggers, so a clock, a script, or your smart home has to put the scene on, and take it off by the same ID in the same zones. An assistant with a terminal can set that up in the same conversation: [Lights on a schedule](@/agents/cli-scripting.md#lights-on-a-schedule) has what to write on each system.

## openrgb_setup

Covers hardware that Hypercolor has no driver for, through [OpenRGB](@/hardware/openrgb-fallback.md). No arguments.

The assistant checks first whether there is a gap at all. Hypercolor's own drivers keep every device they support. Then it goes through installing OpenRGB, setting it up without touching your own OpenRGB settings, and checking again. It asks you how many LEDs hang on each hub channel, because no software can see that. For hardware that neither one supports, it prepares a support request, and sends it only if you say so.

Much of this needs a terminal. An assistant without one gives you the commands to run.
