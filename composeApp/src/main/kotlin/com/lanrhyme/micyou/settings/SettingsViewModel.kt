/*
 * MicYou — Turns your Android device into a high-quality PC microphone.
 * Copyright (C) 2026 LanRhyme <https://github.com/MicYou-Dev/MicYou>
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version, with the MicYou Plugin Exception.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
 * GNU General Public License for more details.
 */

package com.lanrhyme.micyou.settings

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.lanrhyme.micyou.network.CHORD_KEY_OPTIONS
import com.lanrhyme.micyou.network.DEFAULT_CHORD_DOWN
import com.lanrhyme.micyou.network.DEFAULT_CHORD_UP
import com.lanrhyme.micyou.network.VK_RALT
import com.lanrhyme.micyou.network.VK_SPACE
import com.lanrhyme.micyou.network.VK_ENTER
import com.lanrhyme.micyou.network.chordToString
import com.lanrhyme.micyou.network.parseChordString
import com.lanrhyme.micyou.theme.PaletteStyle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.cancel
import java.util.concurrent.atomic.AtomicBoolean
import com.lanrhyme.micyou.settings.Settings
import com.lanrhyme.micyou.settings.SettingsFactory
import com.lanrhyme.micyou.settings.SettingsUiState
import com.lanrhyme.micyou.settings.SettingsViewModel
import com.lanrhyme.micyou.theme.ThemeMode
import com.lanrhyme.micyou.ui.background.BackgroundImagePicker
import com.lanrhyme.micyou.ui.background.BackgroundSettings
import com.lanrhyme.micyou.ui.overlay.FloatingMuteOverlay
import com.lanrhyme.micyou.util.AppLanguage
import com.lanrhyme.micyou.util.Logger
import com.lanrhyme.micyou.viewmodel.VisualizerStyle

/** 底部按键槽位：type=mute（静音功能）或 key（和弦按键）。 */
data class ButtonSlot(
    val type: String = "key",
    val chord: List<Int> = emptyList()
)

/** 四槽默认：静音 / 右Alt / 右Alt+空格 / 回车。 */
val DEFAULT_BUTTON_SLOTS = listOf(
    ButtonSlot(type = "mute", chord = emptyList()),
    ButtonSlot(type = "key", chord = listOf(VK_RALT)),
    ButtonSlot(type = "key", chord = listOf(VK_RALT, VK_SPACE)),
    ButtonSlot(type = "key", chord = listOf(VK_ENTER))
)

data class SettingsUiState(
    val themeMode: ThemeMode = ThemeMode.System,
    val seedColor: Long = 0xFF4A672D,
    val useDynamicColor: Boolean = false,
    val oledPureBlack: Boolean = false,
    val paletteStyle: PaletteStyle = PaletteStyle.TonalSpot,
    val useExpressiveShapes: Boolean = true,
    val language: AppLanguage = AppLanguage.System,
    val autoStart: Boolean = false,
    val autoReconnect: Boolean = false,
    val reconnectRetryCount: Int = 5,
    val reconnectIntervalSeconds: Int = 5,
    val reconnectPeriodicMinutes: Int = 5,
    val keepScreenOn: Boolean = false,
    val volumeKeysSendRemoteKey: Boolean = true,
    val autoDisconnectEnabled: Boolean = false,
    val autoDisconnectHour: Int = 19,
    val autoDisconnectMinute: Int = 30,
    val allowRemoteWake: Boolean = true,
    val volumeChordUp: List<Int> = DEFAULT_CHORD_UP,
    val volumeChordDown: List<Int> = DEFAULT_CHORD_DOWN,
    val buttonSlots: List<ButtonSlot> = DEFAULT_BUTTON_SLOTS,
    val floatingMuteButton: Boolean = false,
    val autoCheckUpdate: Boolean = true,
    val useMirrorDownload: Boolean = false,
    val mirrorCdk: String = "",
    val visualizerStyle: VisualizerStyle = VisualizerStyle.VolumeRing,
    val backgroundSettings: BackgroundSettings = BackgroundSettings(),
    val snackbarMessage: String? = null,
    val showFirstLaunchDialog: Boolean = false,
    val showMirrorCdkDialog: Boolean = false
)

class SettingsViewModel : ViewModel() {
    private val _uiState = MutableStateFlow(SettingsUiState())
    val uiState: StateFlow<SettingsUiState> = _uiState.asStateFlow()
    private val settings = SettingsFactory.getSettings()
    private val closed = AtomicBoolean(false)

    init {
        loadSettings()
    }

    private fun loadSettings() {
        val savedThemeModeName = settings.getString("theme_mode", ThemeMode.System.name)
    val savedThemeMode = try { ThemeMode.valueOf(savedThemeModeName) } catch(e: Exception) { ThemeMode.System }
    val savedSeedColor = settings.getLong("seed_color", 0xFF4A672D)
    val savedUseDynamicColor = settings.getBoolean("use_dynamic_color", false)
    val savedOledPureBlack = settings.getBoolean("oled_pure_black", false)
    val savedPaletteStyleName = settings.getString("palette_style", PaletteStyle.TonalSpot.name)
    val savedPaletteStyle = try { PaletteStyle.valueOf(savedPaletteStyleName) } catch(e: Exception) { PaletteStyle.TonalSpot }
    val savedUseExpressiveShapes = settings.getBoolean("use_expressive_shapes", true)
    val initialLanguage = try {
            AppLanguage.valueOf(settings.getString("language", AppLanguage.System.name))
        } catch(e: Exception) {
            AppLanguage.System
        }
    val savedAutoStart = settings.getBoolean("auto_start", false)
    val savedAutoReconnect = settings.getBoolean("auto_reconnect", false)
    val savedReconnectRetryCount = settings.getInt("reconnect_retry_count", 5)
    val savedReconnectIntervalSeconds = settings.getInt("reconnect_interval_seconds", 5)
    val savedReconnectPeriodicMinutes = settings.getInt("reconnect_periodic_minutes", 5)
    val savedKeepScreenOn = settings.getBoolean("keep_screen_on", false)
    val savedVolumeKeysSendRemoteKey = settings.getBoolean("volume_keys_send_remote_key", true)
    val savedAutoDisconnectEnabled = settings.getBoolean("auto_disconnect_enabled", false)
    val savedAutoDisconnectHour = settings.getInt("auto_disconnect_hour", 19)
    val savedAutoDisconnectMinute = settings.getInt("auto_disconnect_minute", 30)
    val savedAllowRemoteWake = settings.getBoolean("allow_remote_wake", true)
    val savedVolumeChordUp = parseChordString(settings.getString("volume_chord_up", "")).ifEmpty { DEFAULT_CHORD_UP }
    val savedVolumeChordDown = parseChordString(settings.getString("volume_chord_down", "")).ifEmpty { DEFAULT_CHORD_DOWN }
    val savedButtonSlots = (1..4).map { i ->
        val type = settings.getString("btn${i}_type", if (i == 1) "mute" else "key")
        val chord = parseChordString(settings.getString("btn${i}_chord", "")).ifEmpty { DEFAULT_BUTTON_SLOTS[i - 1].chord }
        ButtonSlot(type = if (type == "mute") "mute" else "key", chord = chord)
    }
    val savedFloatingMuteButton = settings.getBoolean("floating_mute_button", false)
    val savedVisualizerStyleName = settings.getString("visualizer_style", VisualizerStyle.VolumeRing.name)
    val savedVisualizerStyle = try {
            VisualizerStyle.valueOf(savedVisualizerStyleName)
        } catch (e: Exception) {
            VisualizerStyle.VolumeRing
        }
    val savedBackgroundImagePath = settings.getString("background_image_path", "")
    val savedBackgroundBrightness = settings.getFloat("background_brightness", 0.5f)
    val savedBackgroundBlur = settings.getFloat("background_blur", 0f)
    val savedCardOpacity = settings.getFloat("card_opacity", 1f)
    val savedEnableHazeEffect = settings.getBoolean("enable_haze_effect", false)
    val savedAutoCheckUpdate = settings.getBoolean("auto_check_update", true)
    val savedUseMirrorDownload = settings.getBoolean("use_mirror_download", false)
    val savedMirrorCdk = settings.getString("mirror_cdk", "")
    val hasLaunchedBefore = settings.getBoolean("has_launched_before", false)
    val shouldShowFirstLaunchDialog = !hasLaunchedBefore
        if (shouldShowFirstLaunchDialog) {
            settings.putBoolean("has_launched_before", true)
        }

        _uiState.update {
            it.copy(
                themeMode = savedThemeMode,
                seedColor = savedSeedColor,
                useDynamicColor = savedUseDynamicColor,
                oledPureBlack = savedOledPureBlack,
                paletteStyle = savedPaletteStyle,
                useExpressiveShapes = savedUseExpressiveShapes,
                language = initialLanguage,
                autoStart = savedAutoStart,
                autoReconnect = savedAutoReconnect,
                reconnectRetryCount = savedReconnectRetryCount,
                reconnectIntervalSeconds = savedReconnectIntervalSeconds,
                reconnectPeriodicMinutes = savedReconnectPeriodicMinutes,
                keepScreenOn = savedKeepScreenOn,
                volumeKeysSendRemoteKey = savedVolumeKeysSendRemoteKey,
                autoDisconnectEnabled = savedAutoDisconnectEnabled,
                autoDisconnectHour = savedAutoDisconnectHour,
                autoDisconnectMinute = savedAutoDisconnectMinute,
                allowRemoteWake = savedAllowRemoteWake,
                volumeChordUp = savedVolumeChordUp,
                volumeChordDown = savedVolumeChordDown,
                buttonSlots = savedButtonSlots,
                floatingMuteButton = savedFloatingMuteButton,
                visualizerStyle = savedVisualizerStyle,
                backgroundSettings = BackgroundSettings(
                    imagePath = savedBackgroundImagePath,
                    brightness = savedBackgroundBrightness,
                    blurRadius = savedBackgroundBlur,
                    cardOpacity = savedCardOpacity,
                    enableHazeEffect = savedEnableHazeEffect
                ),
                autoCheckUpdate = savedAutoCheckUpdate,
                useMirrorDownload = savedUseMirrorDownload,
                mirrorCdk = savedMirrorCdk,
                showFirstLaunchDialog = shouldShowFirstLaunchDialog
            )
        }
    }

    fun setThemeMode(mode: ThemeMode) {
        _uiState.update { it.copy(themeMode = mode) }
        settings.putString("theme_mode", mode.name)
    }

    fun setSeedColor(color: Long) {
        _uiState.update { it.copy(seedColor = color) }
        settings.putLong("seed_color", color)
    }

    fun setUseDynamicColor(enable: Boolean) {
        settings.putBoolean("use_dynamic_color", enable)
        _uiState.update { it.copy(useDynamicColor = enable) }
    }

    fun setOledPureBlack(enabled: Boolean) {
        _uiState.update { it.copy(oledPureBlack = enabled) }
        settings.putBoolean("oled_pure_black", enabled)
    }

    fun setPaletteStyle(style: PaletteStyle) {
        _uiState.update { it.copy(paletteStyle = style) }
        settings.putString("palette_style", style.name)
    }

    fun setUseExpressiveShapes(enabled: Boolean) {
        _uiState.update { it.copy(useExpressiveShapes = enabled) }
        settings.putBoolean("use_expressive_shapes", enabled)
    }

    fun setLanguage(language: AppLanguage) {
        Logger.i("SettingsViewModel", "Setting language to ${language.name}")
        _uiState.update { it.copy(language = language) }
        settings.putString("language", language.name)
    }

    fun setAutoStart(enabled: Boolean) {
        _uiState.update { it.copy(autoStart = enabled) }
        settings.putBoolean("auto_start", enabled)
    }

    fun setAutoReconnect(enabled: Boolean) {
        _uiState.update { it.copy(autoReconnect = enabled) }
        settings.putBoolean("auto_reconnect", enabled)
    }

    fun setReconnectRetryCount(count: Int) {
        val safe = count.coerceIn(1, 20)
        _uiState.update { it.copy(reconnectRetryCount = safe) }
        settings.putInt("reconnect_retry_count", safe)
    }

    fun setReconnectIntervalSeconds(seconds: Int) {
        val safe = seconds.coerceIn(1, 120)
        _uiState.update { it.copy(reconnectIntervalSeconds = safe) }
        settings.putInt("reconnect_interval_seconds", safe)
    }

    fun setReconnectPeriodicMinutes(minutes: Int) {
        val safe = minutes.coerceIn(0, 60)
        _uiState.update { it.copy(reconnectPeriodicMinutes = safe) }
        settings.putInt("reconnect_periodic_minutes", safe)
    }

    fun setKeepScreenOn(enabled: Boolean) {
        _uiState.update { it.copy(keepScreenOn = enabled) }
        settings.putBoolean("keep_screen_on", enabled)
    }

    fun setVolumeKeysSendRemoteKey(enabled: Boolean) {
        _uiState.update { it.copy(volumeKeysSendRemoteKey = enabled) }
        settings.putBoolean("volume_keys_send_remote_key", enabled)
    }

    fun setAutoDisconnectEnabled(enabled: Boolean) {
        _uiState.update { it.copy(autoDisconnectEnabled = enabled) }
        settings.putBoolean("auto_disconnect_enabled", enabled)
    }

    fun setAutoDisconnectTime(hour: Int, minute: Int) {
        val h = hour.coerceIn(0, 23)
        val m = minute.coerceIn(0, 59)
        _uiState.update { it.copy(autoDisconnectHour = h, autoDisconnectMinute = m) }
        settings.putInt("auto_disconnect_hour", h)
        settings.putInt("auto_disconnect_minute", m)
    }

    fun setAllowRemoteWake(enabled: Boolean) {
        _uiState.update { it.copy(allowRemoteWake = enabled) }
        settings.putBoolean("allow_remote_wake", enabled)
    }

    fun setVolumeChordUp(vks: List<Int>) {
        val clean = vks.filter { it in CHORD_KEY_OPTIONS }.distinct()
        _uiState.update { it.copy(volumeChordUp = clean) }
        settings.putString("volume_chord_up", chordToString(clean))
    }

    fun setVolumeChordDown(vks: List<Int>) {
        val clean = vks.filter { it in CHORD_KEY_OPTIONS }.distinct()
        _uiState.update { it.copy(volumeChordDown = clean) }
        settings.putString("volume_chord_down", chordToString(clean))
    }

    fun setButtonSlot(index: Int, slot: ButtonSlot) {
        if (index !in 0..3) return
        val clean = if (slot.type == "mute") {
            ButtonSlot(type = "mute", chord = emptyList())
        } else {
            ButtonSlot(type = "key", chord = slot.chord.filter { it in CHORD_KEY_OPTIONS }.distinct())
        }
        if (clean.type == "key" && clean.chord.isEmpty()) return
        _uiState.update { st ->
            st.copy(buttonSlots = st.buttonSlots.toMutableList().also { it[index] = clean })
        }
        settings.putString("btn${index + 1}_type", clean.type)
        settings.putString("btn${index + 1}_chord", chordToString(clean.chord))
    }

    /** 一次性写入四个槽位（按键列表页拖拽排序后调用，避免逐槽位触发多次重组）。 */
    fun setButtonSlots(slots: List<ButtonSlot>) {
        val clean = (0..3).map { i ->
            val raw = slots.getOrElse(i) { DEFAULT_BUTTON_SLOTS[i] }
            if (raw.type == "mute") {
                ButtonSlot(type = "mute", chord = emptyList())
            } else {
                val chord = raw.chord.filter { it in CHORD_KEY_OPTIONS }.distinct()
                if (chord.isEmpty()) DEFAULT_BUTTON_SLOTS[i] else ButtonSlot(type = "key", chord = chord)
            }
        }
        _uiState.update { it.copy(buttonSlots = clean) }
        clean.forEachIndexed { i, slot ->
            settings.putString("btn${i + 1}_type", slot.type)
            settings.putString("btn${i + 1}_chord", chordToString(slot.chord))
        }
    }

    fun setFloatingMuteButton(enabled: Boolean) {
        Logger.i("SettingsViewModel", "Floating mute button -> $enabled")
        _uiState.update { it.copy(floatingMuteButton = enabled) }
        settings.putBoolean("floating_mute_button", enabled)
        FloatingMuteOverlay.sync()
    }

    fun setVisualizerStyle(style: VisualizerStyle) {
        _uiState.update { it.copy(visualizerStyle = style) }
        settings.putString("visualizer_style", style.name)
    }

    fun setAutoCheckUpdate(enabled: Boolean) {
        _uiState.update { it.copy(autoCheckUpdate = enabled) }
        settings.putBoolean("auto_check_update", enabled)
    }

    fun setUseMirrorDownload(enabled: Boolean) {
        if (enabled) {
            // Show dialog first, don't change the state yet
            // User needs to confirm with CDK before enabling
            _uiState.update { it.copy(showMirrorCdkDialog = true) }
        } else {
            _uiState.update { it.copy(useMirrorDownload = false) }
            settings.putBoolean("use_mirror_download", false)
        }
    }

    fun setMirrorCdk(cdk: String) {
        _uiState.update { it.copy(mirrorCdk = cdk) }
        settings.putString("mirror_cdk", cdk)
    }

    fun confirmMirrorCdk(cdk: String) {
        if (cdk.isBlank()) return
        setMirrorCdk(cdk)
        _uiState.update {
            it.copy(
                useMirrorDownload = true,
                showMirrorCdkDialog = false
            )
        }
        settings.putBoolean("use_mirror_download", true)
    }

    fun dismissMirrorCdkDialog() {
        _uiState.update { it.copy(showMirrorCdkDialog = false) }
    }

    fun setBackgroundImage(path: String?) {
        val newSettings = _uiState.value.backgroundSettings.copy(imagePath = path ?: "")
        _uiState.update { it.copy(backgroundSettings = newSettings) }
        settings.putString("background_image_path", path ?: "")
    }

    fun setBackgroundBrightness(brightness: Float) {
        val newSettings = _uiState.value.backgroundSettings.copy(brightness = brightness)
        _uiState.update { it.copy(backgroundSettings = newSettings) }
        settings.putFloat("background_brightness", brightness)
    }

    fun setBackgroundBlur(blurRadius: Float) {
        val newSettings = _uiState.value.backgroundSettings.copy(blurRadius = blurRadius)
        _uiState.update { it.copy(backgroundSettings = newSettings) }
        settings.putFloat("background_blur", blurRadius)
    }

    fun setCardOpacity(opacity: Float) {
        val newSettings = _uiState.value.backgroundSettings.copy(cardOpacity = opacity)
        _uiState.update { it.copy(backgroundSettings = newSettings) }
        settings.putFloat("card_opacity", opacity)
    }

    fun setEnableHazeEffect(enabled: Boolean) {
        val newSettings = _uiState.value.backgroundSettings.copy(enableHazeEffect = enabled)
        _uiState.update { it.copy(backgroundSettings = newSettings) }
        settings.putBoolean("enable_haze_effect", enabled)
    }

    fun clearBackgroundImage() {
        setBackgroundImage("")
    }

    fun pickBackgroundImage() {
        BackgroundImagePicker.pickImage(viewModelScope) { path ->
            path?.let { setBackgroundImage(it) }
        }
    }

    fun showSnackbar(message: String) {
        _uiState.update { it.copy(snackbarMessage = message) }
    }

    fun clearSnackbar() {
        _uiState.update { it.copy(snackbarMessage = null) }
    }

    fun dismissFirstLaunchDialog() {
        _uiState.update { it.copy(showFirstLaunchDialog = false) }
    }

    fun exportLog(onResult: (String?) -> Unit) {
        val path = Logger.getLogFilePath()
        onResult(path)
    }

    fun close() {
        if (closed.compareAndSet(false, true)) viewModelScope.cancel()
    }
}
