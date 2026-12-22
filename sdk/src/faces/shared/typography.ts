import type { FaceContext } from 'hypercolor'

/**
 * The widest centered line that stays on the panel between two heights.
 *
 * A round panel's inscribed square is the safe rectangle for a whole
 * layout, but a single line near the middle has far more room than that:
 * the panel is as wide as its chord at the line's far edge. Other shapes
 * give every line the safe width.
 */
export function clearWidth(ctx: FaceContext, top: number, bottom: number, inset: number): number {
    if (!ctx.display.circular) {
        return Math.max(0, ctx.display.safeArea.width - 2 * inset)
    }
    const radius = Math.min(ctx.width, ctx.height) / 2 - inset
    const centerY = ctx.height / 2
    const reach = Math.max(Math.abs(top - centerY), Math.abs(bottom - centerY))
    if (reach >= radius) return 0
    return 2 * Math.sqrt(radius * radius - reach * reach)
}

/** Seconds a measured line stands before it is measured again. */
const REMEASURE_SECONDS = 1

/**
 * Keeps one line of type inside its room, whatever font it is set in.
 *
 * Fonts differ in width by more than half, so a size chosen for a narrow
 * one runs off the panel in a wide one. The returned function answers the
 * size to set: `wanted`, or the largest that fits `room`. Everything in the
 * line must be sized in `em` or `ch`, so its width follows its font size.
 *
 * `key` names whatever changes the line's width in ems, such as its font.
 * The line is also measured again each second, because the first measure
 * can land before the font does and the fallback has different widths.
 */
export function createLineFit(line: HTMLElement) {
    let measuredKey: string | null = null
    let measuredAt = Number.NEGATIVE_INFINITY
    let ems = 0
    return (wanted: number, room: number, key: string, time: number): number => {
        if (key !== measuredKey || time - measuredAt >= REMEASURE_SECONDS) {
            const width = line.offsetWidth
            // A hidden line has no width, and says nothing about its font.
            if (width > 0) {
                ems = width / Number.parseFloat(getComputedStyle(line).fontSize)
                measuredKey = key
                measuredAt = time
            }
        }
        return ems > 0 ? Math.min(wanted, room / ems) : wanted
    }
}
