/** The speeds Parrot offers, in Settings and in the overlay. */
export const TTS_SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2];

/** A speed as people read it, e.g. 1.25 -> "1.25×". */
export const formatSpeed = (speed: number) => `${speed}×`;
