use serde::Deserialize;

/// A value over time: a constant (`2.5`) or keys (`[[0, 116], [5.4, 122]]`) eased in and out
/// between consecutive keys and held before the first key and after the last.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Track {
    Const(f32),
    Keys(Vec<(f32, f32)>),
}

impl Default for Track {
    fn default() -> Self {
        Self::Const(0.0)
    }
}

impl From<f32> for Track {
    fn from(v: f32) -> Self {
        Self::Const(v)
    }
}

impl Track {
    #[must_use]
    pub fn at(&self, t: f32) -> f32 {
        let keys = match self {
            Self::Const(v) => return *v,
            Self::Keys(keys) => keys,
        };
        let (Some(&(t_first, v_first)), Some(&(t_last, v_last))) = (keys.first(), keys.last())
        else {
            return 0.0;
        };
        if t <= t_first {
            return v_first;
        }
        if t >= t_last {
            return v_last;
        }
        let i = keys.partition_point(|&(tk, _)| tk <= t);
        let (t0, v0) = keys[i - 1];
        let (t1, v1) = keys[i];
        v0 + (v1 - v0) * ease_in_out_cubic((t - t0) / (t1 - t0))
    }

    /// Key times must rise strictly; returns the first offending index.
    pub(crate) fn unordered_key(&self) -> Option<usize> {
        match self {
            Self::Const(_) => None,
            Self::Keys(keys) => keys
                .windows(2)
                .position(|w| w[1].0 <= w[0].0)
                .map(|i| i + 1),
        }
    }

    pub(crate) const fn is_empty(&self) -> bool {
        matches!(self, Self::Keys(keys) if keys.is_empty())
    }
}

#[must_use]
pub fn ease_in_out_cubic(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_outside_keys_and_eases_between_them() {
        let track = Track::Keys(vec![(1.0, 10.0), (3.0, 20.0), (4.0, 0.0)]);
        assert_eq!(track.at(0.0), 10.0);
        assert_eq!(track.at(1.0), 10.0);
        assert_eq!(track.at(2.0), 15.0);
        assert!(track.at(1.5) < 12.5, "eases in rather than moving linearly");
        assert_eq!(track.at(3.0), 20.0);
        assert_eq!(track.at(9.0), 0.0);
    }

    #[test]
    fn parses_constants_and_keys_from_json() {
        let tracks: Vec<Track> = serde_json::from_str("[2.5, [[0, 1], [2, 3]]]").unwrap();
        assert_eq!(tracks[0], Track::Const(2.5));
        assert_eq!(tracks[1], Track::Keys(vec![(0.0, 1.0), (2.0, 3.0)]));
    }
}
