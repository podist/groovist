// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager

/** A change of audio focus, as the player acts on it (PLY-10). */
enum class FocusChange {
    /** Regained after a transient loss: resume if it was paused for it. */
    GAIN,

    /** A call or similar: pause until regained. */
    LOSS_TRANSIENT,

    /** Another app took over: pause for good. */
    LOSS,
}

/**
 * Android audio focus for music (PLY-10). A notification that may duck is left to the
 * system, which lowers our volume itself; anything else that takes focus for a while pauses
 * playback until it's back, and taking it for good stops it. [RustPlayer] acquires focus
 * before Rust may sound. Changes arrive on the main looper.
 */
class AudioFocus(
    context: Context,
    onChange: (FocusChange) -> Unit,
) {
    private val audio = context.getSystemService(AudioManager::class.java)

    /** We may sound: granted and not lost since. */
    private var held = false

    /** In the focus stack (granted, maybe lost for a moment): must be abandoned. */
    private var requested = false
    private val request =
        AudioFocusRequest
            .Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(
                AudioAttributes
                    .Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
            ).setWillPauseWhenDucked(false)
            .setOnAudioFocusChangeListener { change ->
                // A change queued before release() arrives after it: not ours any more.
                if (!requested) return@setOnAudioFocusChangeListener
                when (change) {
                    AudioManager.AUDIOFOCUS_GAIN -> {
                        held = true
                        onChange(FocusChange.GAIN)
                    }
                    // The system ducks us: nothing to do.
                    AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> Unit
                    AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                        held = false
                        onChange(FocusChange.LOSS_TRANSIENT)
                    }
                    AudioManager.AUDIOFOCUS_LOSS -> {
                        // Still requested: the player's release() abandons it.
                        held = false
                        onChange(FocusChange.LOSS)
                    }
                }
            }.build()

    /**
     * Requests focus unless held; false if denied (e.g. during a call). After a transient
     * loss it asks again rather than assume: the user may press play mid-call.
     */
    fun acquire(): Boolean {
        if (!held) {
            held = audio.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
            requested = requested || held
        }
        return held
    }

    fun release() {
        if (requested) audio.abandonAudioFocusRequest(request)
        held = false
        requested = false
    }
}
