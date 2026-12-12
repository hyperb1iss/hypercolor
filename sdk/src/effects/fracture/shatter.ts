/**
 * Shard geometry for Fracture: one strike cracks the plane into a fan of
 * flat polygons around the point of impact.
 *
 * Rays leave the strike at uneven angles and jagged rings cross them, so
 * every cell between two rays and two rings is one shard. Shards are inset
 * toward their own centers, which leaves dark seams between them.
 */

export interface Point {
    x: number
    y: number
}

export interface Shard {
    /** Polygon corners, already inset, in canvas pixels. */
    points: Point[]
    /** Shard center. */
    cx: number
    cy: number
    /** Unit vector from the strike through the shard center. */
    dx: number
    dy: number
    /** Ring index, 0 at the strike. */
    ring: number
    /** 0 at the strike, 1 at the outer edge of the crack. */
    depth: number
    /** Which of the strike's tones this shard takes: 0 primary, 1 secondary. */
    tone: 0 | 1
    /** Per-shard random in [0, 1), for lifetimes and spin. */
    roll: number
}

export interface ShatterOptions {
    /** Rays leaving the strike. */
    rays: number
    /** Rings crossing the rays. */
    rings: number
    /** Radius of the outermost ring in pixels. */
    reach: number
    /** Width of the dark seam between neighbouring shards, in pixels. */
    seam: number
    /** Share of cells that become shards; the rest stay dark. */
    fill: number
    seed: number
}

/** Small deterministic generator, so one seed always cracks the same way. */
export function mulberry32(seed: number): () => number {
    let state = seed >>> 0
    return () => {
        state = (state + 0x6d2b79f5) >>> 0
        let t = state
        t = Math.imul(t ^ (t >>> 15), t | 1)
        t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296
    }
}

function insetPolygon(points: Point[], cx: number, cy: number, seam: number): Point[] | null {
    let nearest = Number.POSITIVE_INFINITY
    for (const point of points) nearest = Math.min(nearest, Math.hypot(point.x - cx, point.y - cy))
    // A shard thinner than its own seam would vanish or flip inside out.
    if (nearest <= seam * 1.2) return null
    return points.map((point) => {
        const distance = Math.hypot(point.x - cx, point.y - cy)
        const keep = (distance - seam) / distance
        return { x: cx + (point.x - cx) * keep, y: cy + (point.y - cy) * keep }
    })
}

export function shatter(x: number, y: number, options: ShatterOptions): Shard[] {
    const rays = Math.max(3, Math.round(options.rays))
    const rings = Math.max(1, Math.round(options.rings))
    const random = mulberry32(options.seed)
    const sector = (Math.PI * 2) / rays
    const spin = random() * Math.PI * 2

    const angles: number[] = []
    for (let i = 0; i < rays; i++) angles.push(spin + (i + (random() - 0.5) * 0.8) * sector)

    // Ring radii grow faster than linearly, so shards get larger as the
    // crack runs out. Each ray crosses each ring at its own jagged radius.
    const radius: number[][] = []
    for (let ring = 0; ring <= rings; ring++) {
        const base = options.reach * (ring / rings) ** 1.3
        const gap = options.reach * ((ring / rings) ** 1.3 - (Math.max(0, ring - 1) / rings) ** 1.3)
        const row: number[] = []
        for (let i = 0; i < rays; i++) row.push(ring === 0 ? 0 : base + (random() - 0.5) * gap * 0.75)
        radius.push(row)
    }

    const corner = (ray: number, ring: number): Point => {
        const index = ray % rays
        return {
            x: x + Math.cos(angles[index]) * radius[ring][index],
            y: y + Math.sin(angles[index]) * radius[ring][index],
        }
    }

    const shards: Shard[] = []
    for (let ring = 0; ring < rings; ring++) {
        for (let ray = 0; ray < rays; ray++) {
            // The core around the strike is nearly always whole, so every
            // crack has a solid center to radiate from.
            const lit = random() < (ring === 0 ? Math.max(options.fill, 0.9) : options.fill)
            const tone: 0 | 1 = random() < 0.3 ? 1 : 0
            const roll = random()
            if (!lit) continue

            const outline =
                ring === 0
                    ? [{ x, y }, corner(ray, 1), corner(ray + 1, 1)]
                    : [corner(ray, ring), corner(ray + 1, ring), corner(ray + 1, ring + 1), corner(ray, ring + 1)]
            let cx = 0
            let cy = 0
            for (const point of outline) {
                cx += point.x
                cy += point.y
            }
            cx /= outline.length
            cy /= outline.length

            const points = insetPolygon(outline, cx, cy, options.seam)
            if (!points) continue
            const away = Math.hypot(cx - x, cy - y) || 1
            shards.push({
                cx,
                cy,
                depth: (ring + 0.5) / rings,
                dx: (cx - x) / away,
                dy: (cy - y) / away,
                points,
                ring,
                roll,
                tone,
            })
        }
    }
    return shards
}
