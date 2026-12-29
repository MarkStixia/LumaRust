//! Sub-Zero: единая монотонная кривая «ползунок (-50..=100) → железо + оверлей».
//!
//! Чистая функция без Win32/tokio — её можно тестировать на любой платформе.
//! UI (flyout) и WindowsBackend используют [`sub_zero_mapping`], чтобы движение
//! ползунка `100 → 50 → 0 → -10 → -50` давало строго монотонно убывающую
//! аппаратную яркость и только растущую alpha оверлея (без скачков к 100%).

/// Состояние затемнения одного монитора для значения ползунка `v`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubZeroState {
    /// Аппаратная яркость 0..=100. При `v < 0` фиксирована на 0 (никогда не 100).
    pub hardware: u8,
    /// Значение яркости оверлея, передаваемое в `set_brightness(overlay|…)`:
    /// 100 = оверлей выключен (alpha 0, `SW_HIDE`), 0 = alpha 217 (полное затемнение).
    pub overlay_brightness: u8,
    /// Итоговая alpha оверлея 0..=217 (то, что реально покажет `OverlayManager`).
    pub overlay_alpha: u8,
}

/// Alpha оверлея для значения яркости: 100 → 0, 0 → 217. Зеркало `overlay.rs`.
pub fn alpha_for_brightness(brightness: u8) -> u8 {
    let dim = (100u32.saturating_sub(brightness as u32)).min(100);
    ((dim * 217) / 100) as u8
}

/// Значение яркости оверлея, дающее заданную alpha (обратная `alpha_for_brightness`).
pub fn brightness_for_alpha(alpha: u8) -> u8 {
    let alpha = alpha.min(217) as u32;
    // round(alpha * 100 / 217) через целочисленную арифметику.
    let dim = ((alpha * 100 + 108) / 217).min(100);
    (100 - dim) as u8
}

/// Отобразить значение ползунка `v` (-50..=100) в состояние монитора.
///
/// Аппаратный монитор (`is_software = false`, DDC/CI / WMI / SDR):
/// - `v >= 0`: hardware = `v`, оверлей выключен (alpha 0, `SW_HIDE`).
/// - `v < 0`: hardware фиксирован на 0, alpha оверлея = `(-v)/50 * 217` (0..=217).
///
/// Программный монитор `[SW]` (`is_software = true`), единая монотонная кривая:
/// - `v = 100` → alpha 0 (`SW_HIDE`);
/// - `v = 0` → alpha 180 (Sub-Zero включён) или 217 (выключен);
/// - `v` в `-50..0` → плавный рост alpha от 180 до 217.
pub fn sub_zero_mapping(v: f32, sub_zero: bool, is_software: bool) -> SubZeroState {
    let v = v.clamp(-50.0, 100.0);
    if is_software {
        let alpha;
        if v >= 0.0 {
            // v=100 → 0; v=0 → 180 (sub-zero) или 217 (без sub-zero).
            let span = if sub_zero { 180.0 } else { 217.0 };
            alpha = ((100.0 - v) * span / 100.0).round().clamp(0.0, 217.0) as u8;
        } else {
            let neg = -v; // 0..50
            alpha = if sub_zero {
                // Плавный рост 180 → 217 на всём диапазоне Sub-Zero.
                (180.0 + neg / 50.0 * 37.0).round().clamp(0.0, 217.0) as u8
            } else {
                // v < 0 при выключенном Sub-Zero недостижим (ползунок от 0); держим максимум.
                217u8
            };
        }
        let overlay_brightness = brightness_for_alpha(alpha);
        SubZeroState {
            hardware: 0,
            overlay_brightness,
            overlay_alpha: alpha_for_brightness(overlay_brightness),
        }
    } else if v >= 0.0 {
        // Аппаратный монитор в положительной зоне: железо = v, оверлей скрыт.
        SubZeroState {
            hardware: v.round().clamp(0.0, 100.0) as u8,
            overlay_brightness: 100,
            overlay_alpha: 0,
        }
    } else {
        // Аппаратный монитор в минусе: железо 0, оверлей берёт всю отрицательную часть.
        let neg = -v; // 0..50
                      // overlay_brightness = (50 - neg) * 2 → alpha = neg * 434 / 100 = (-v)/50 * 217.
        let overlay_brightness = ((50.0 - neg) * 2.0).round().clamp(0.0, 100.0) as u8;
        SubZeroState {
            hardware: 0,
            overlay_brightness,
            overlay_alpha: alpha_for_brightness(overlay_brightness),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOTION: [f32; 5] = [100.0, 50.0, 0.0, -10.0, -50.0];

    /// Аппаратный монитор + Sub-Zero: 100 → 50 → 0 → -10 → -50.
    /// Аппаратная убывает и после ухода в минус остаётся 0; alpha только растёт;
    /// скачков к 100 нет.
    #[test]
    fn sub_zero_motion_hardware_is_monotonic() {
        let states: Vec<SubZeroState> = MOTION
            .iter()
            .map(|&v| sub_zero_mapping(v, true, false))
            .collect();
        let hw: Vec<u8> = states.iter().map(|s| s.hardware).collect();
        let alpha: Vec<u8> = states.iter().map(|s| s.overlay_alpha).collect();

        assert_eq!(hw, vec![100, 50, 0, 0, 0]);
        // Аппаратная монотонно не возрастает.
        for w in hw.windows(2) {
            assert!(w[0] >= w[1], "hardware jump up: {hw:?}");
        }
        // После ухода в минус аппаратная зафиксирована на 0 (не прыгает к 100).
        assert_eq!(hw[3], 0);
        assert_eq!(hw[4], 0);
        // Alpha только растёт.
        for a in alpha.windows(2) {
            assert!(a[0] <= a[1], "alpha jump down: {alpha:?}");
        }
        assert_eq!(alpha, vec![0, 0, 0, 43, 217]);
    }

    /// Программный монитор `[SW]` + Sub-Zero: alpha строго растёт 0 → 217.
    #[test]
    fn sub_zero_motion_software_is_monotonic() {
        let states: Vec<SubZeroState> = MOTION
            .iter()
            .map(|&v| sub_zero_mapping(v, true, true))
            .collect();
        let alpha: Vec<u8> = states.iter().map(|s| s.overlay_alpha).collect();

        // Строго монотонно убывающая «яркость» = строго растущая alpha.
        for a in alpha.windows(2) {
            assert!(a[0] < a[1], "alpha not strictly increasing: {alpha:?}");
        }
        assert_eq!(alpha, vec![0, 88, 180, 186, 217]);
        // Аппаратная яркость программных мониторов всегда 0.
        assert!(states.iter().all(|s| s.hardware == 0));
        // Ключевые точки кривой: v=100 → alpha 0, v=0 → alpha 180, v=-50 → 217.
        assert_eq!(states[0].overlay_alpha, 0);
        assert_eq!(states[2].overlay_alpha, 180);
        assert_eq!(states[4].overlay_alpha, 217);
    }

    /// Программный монитор без Sub-Zero: полная кривая 100 → 0..217.
    #[test]
    fn software_without_sub_zero_uses_full_curve() {
        let s100 = sub_zero_mapping(100.0, false, true);
        let s0 = sub_zero_mapping(0.0, false, true);
        assert_eq!(s100.overlay_alpha, 0);
        assert_eq!(s0.overlay_alpha, 217);
    }

    /// Аппаратный монитор без Sub-Zero: только железо, оверлей всегда скрыт.
    #[test]
    fn hardware_without_sub_zero_has_no_overlay() {
        for v in [0.0, 50.0, 100.0] {
            let s = sub_zero_mapping(v, false, false);
            assert_eq!(s.hardware, v as u8);
            assert_eq!(s.overlay_alpha, 0);
            assert_eq!(s.overlay_brightness, 100);
        }
    }

    /// Полный цикл ползунка 100 → 80 → 50 → 0 → -10 → -30 → -50 → 0 → 100 для
    /// аппаратного и [SW] монитора: alpha плавно растёт на фазе затемнения и
    /// плавно возвращается, без скачков и без «мигания» к 100%.
    #[test]
    fn sub_zero_full_cycle_alpha_is_smooth() {
        const CYCLE: [f32; 9] = [100.0, 80.0, 50.0, 0.0, -10.0, -30.0, -50.0, 0.0, 100.0];

        // Аппаратный монитор + Sub-Zero.
        let hw_states: Vec<SubZeroState> = CYCLE
            .iter()
            .map(|&v| sub_zero_mapping(v, true, false))
            .collect();
        let hw_alpha: Vec<u8> = hw_states.iter().map(|s| s.overlay_alpha).collect();
        let hw_hw: Vec<u8> = hw_states.iter().map(|s| s.hardware).collect();
        // Фаза затемнения (100 → -50, первые 7 шагов): alpha монотонно не убывает.
        for a in hw_alpha[..7].windows(2) {
            assert!(
                a[0] <= a[1],
                "hardware alpha jump down in dim phase: {hw_alpha:?}"
            );
        }
        // В минусе аппаратная зафиксирована на 0 (не мигает к 100).
        assert_eq!(&hw_hw[..7], &[100, 80, 50, 0, 0, 0, 0]);
        // Возврат к 100: alpha снова 0, hardware снова 100.
        assert_eq!(hw_alpha[8], 0);
        assert_eq!(hw_hw[8], 100);
        // Плавность: максимальный шаг alpha на фазе затемнения ограничен (нет скачка 0→217).
        let max_step = hw_alpha[..7]
            .windows(2)
            .map(|w| w[1].saturating_sub(w[0]))
            .max()
            .unwrap_or(0);
        assert!(
            max_step <= 100,
            "hardware alpha step too jumpy: {max_step} in {hw_alpha:?}"
        );

        // Программный монитор [SW] + Sub-Zero.
        let sw_states: Vec<SubZeroState> = CYCLE
            .iter()
            .map(|&v| sub_zero_mapping(v, true, true))
            .collect();
        let sw_alpha: Vec<u8> = sw_states.iter().map(|s| s.overlay_alpha).collect();
        // Фаза затемнения: alpha строго не убывает и плавно растёт 0 → 217.
        for a in sw_alpha[..7].windows(2) {
            assert!(
                a[0] <= a[1],
                "software alpha jump down in dim phase: {sw_alpha:?}"
            );
        }
        assert_eq!(sw_alpha[0], 0);
        assert_eq!(sw_alpha[6], 217);
        // Плавность: шаг на фазе затемнения ограничен.
        let sw_max_step = sw_alpha[..7]
            .windows(2)
            .map(|w| w[1].saturating_sub(w[0]))
            .max()
            .unwrap_or(0);
        assert!(
            sw_max_step <= 100,
            "software alpha step too jumpy: {sw_max_step} in {sw_alpha:?}"
        );
        // Возврат к 100: alpha снова 0.
        assert_eq!(sw_alpha[8], 0);
    }

    /// Round-trip alpha ↔ brightness (с погрешностью ≤ 1 из-за целочисленного клампа).
    #[test]
    fn alpha_brightness_roundtrip() {
        for b in [0u8, 14, 17, 43, 59, 80, 98, 100] {
            let a = alpha_for_brightness(b);
            let back = brightness_for_alpha(a);
            assert!(
                alpha_for_brightness(back) <= a && a - alpha_for_brightness(back) <= 1,
                "roundtrip broken for brightness {b}: alpha {a} -> brightness {back} -> alpha {}",
                alpha_for_brightness(back)
            );
        }
    }

    /// Регрессия чёрного мерцания SW-монитора при drag ползунка.
    ///
    /// Баг: UI делал ДВА вызова `set_brightness` на один и тот же оверлей — сначала
    /// `(hardware = 0, что для [SW] всегда 0)` → `alpha_for_brightness(0) = 217`
    /// (сплошной чёрный), потом реальное `overlay_brightness`. На каждом шаге drag
    /// оверлей мигал: чёрный (217) → цель. Фикс: для [SW] только один overlay-вызов.
    #[test]
    fn software_drag_overlay_no_black_flash() {
        // Drag SW-монитора (Sub-Zero выкл): 100 -> 70 -> 40 -> 10.
        const DRAG: [f32; 4] = [100.0, 70.0, 40.0, 10.0];

        // Багованный план: на каждый шаг [hardware=0, overlay]. Оверлей-поток применяет
        // alpha_for_brightness к каждому SetBrightness подряд.
        let buggy: Vec<u8> = DRAG
            .iter()
            .flat_map(|&v| {
                let s = sub_zero_mapping(v, false, true);
                // hardware-вызов: brightness 0 -> alpha 217 (чёрный spike перед целью).
                [
                    alpha_for_brightness(0),
                    alpha_for_brightness(s.overlay_brightness),
                ]
            })
            .collect();

        // Чёрный spike 217 присутствует на каждом шаге (баг): 217 чередуются с целью.
        assert_eq!(buggy.len(), 8);
        for pair in buggy.chunks(2) {
            assert_eq!(
                pair[0], 217,
                "каждый шаг drag должен мигать чёрным первым: {buggy:?}"
            );
        }

        // Исправленный план: только overlay-вызов на шаг (без hardware=0 spike).
        let fixed: Vec<u8> = DRAG
            .iter()
            .map(|&v| alpha_for_brightness(sub_zero_mapping(v, false, true).overlay_brightness))
            .collect();

        // Промежуточные шаги никогда не чёрные (217 только на полном затемнении v=0).
        for (i, &a) in fixed.iter().enumerate() {
            if i + 1 < fixed.len() {
                assert!(a < 217, "чёрный spike на промежуточном шаге {i}: alpha {a}");
            }
        }
        // Alpha монотонно растёт по мере затемнения 100 -> 10 (плавно, без скачков).
        for w in fixed.windows(2) {
            assert!(w[0] <= w[1], "alpha не монотонна при затемнении: {fixed:?}");
        }
        // Конкретные значения кривой: 100->0, 70->65, 40->130, 10->195.
        assert_eq!(fixed, vec![0, 65, 130, 195]);
    }
}
