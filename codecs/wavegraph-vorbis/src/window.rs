// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use core::f64::consts;

use num_traits::float::Float;

/// For a given window size, generates the curve of the left-half of the window.
pub(super) fn fill_window(slope: &mut [f32]) {
    let len = slope.len();
    let denom = f64::from(len as u32);

    for (i, s) in slope.iter_mut().enumerate() {
        let num = f64::from(i as u32) + 0.5;
        let frac = consts::FRAC_PI_2 * (num / denom);
        *s = (consts::FRAC_PI_2 * Float::sin(frac).powi(2)).sin() as f32
    }
}
