package com.luci.wearables.data

/** Sequence-gap, rate and malformed-line accounting for one USB session. Uses the board's wrapping uint32 counters. */
class StreamStats {
    var samples = 0L
        private set
    var gaps = 0L
        private set
    var missedSamples = 0L
        private set
    var malformed = 0L
        private set
    var deviceErrors = 0L
        private set
    private var lastSequence: Long? = null
    private val arrivalTimes = LongArray(64)
    private var arrivalCount = 0
    private var arrivalIndex = 0

    fun onSample(sequence: Long, arrivedAtMs: Long) {
        lastSequence?.let { previous ->
            val expected = (previous + 1) and 0xFFFF_FFFFL
            if (sequence != expected) {
                gaps++
                missedSamples += ((sequence - expected) and 0xFFFF_FFFFL).coerceAtMost(1_000_000)
            }
        }
        lastSequence = sequence
        samples++
        arrivalTimes[arrivalIndex] = arrivedAtMs
        arrivalIndex = (arrivalIndex + 1) % arrivalTimes.size
        if (arrivalCount < arrivalTimes.size) arrivalCount++
    }

    fun onMalformed(count: Int) {
        malformed += count
    }

    fun onDeviceError() {
        deviceErrors++
    }

    /** Samples per second over the last up-to-64 arrivals. */
    fun rateHz(): Double {
        if (arrivalCount < 2) return 0.0
        val newest = arrivalTimes[(arrivalIndex - 1 + arrivalTimes.size) % arrivalTimes.size]
        val oldest = arrivalTimes[(arrivalIndex - arrivalCount + arrivalTimes.size) % arrivalTimes.size]
        val span = newest - oldest
        return if (span <= 0) 0.0 else (arrivalCount - 1) * 1000.0 / span
    }

    /** The board restarted or a new session began: a sequence restart is not a gap. */
    fun resetSequence() {
        lastSequence = null
    }
}
