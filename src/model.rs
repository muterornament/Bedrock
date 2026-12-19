//! BRM1: a bounded two-layer quantized dense classifier.
//!
//! Wire format: "BRM1", input count, hidden count, output count, hidden
//! right-shift; hidden i32 LE biases, hidden row-major i8 weights,
//! output i32 LE biases, output row-major i8 weights. All dimensions are
//! nonzero. Hidden values use ReLU, arithmetic shift and clamp to 0..127.
//! Output scores are signed i64 accumulator values, not probabilities.

pub const MAX_INPUTS: usize = 16;
pub const MAX_HIDDEN: usize = 32;
pub const MAX_OUTPUTS: usize = 16;
pub const MAX_MODEL_BYTES: usize =
    8 + MAX_HIDDEN * (4 + MAX_INPUTS) + MAX_OUTPUTS * (4 + MAX_HIDDEN);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelError {
    Header,
    Dimensions,
    Shift,
    Length,
    InputCount,
}

#[derive(Clone, Copy, Debug)]
pub struct Model<'a> {
    inputs: usize,
    hidden: usize,
    outputs: usize,
    shift: u8,
    hidden_bias: &'a [u8],
    hidden_weights: &'a [u8],
    output_bias: &'a [u8],
    output_weights: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prediction {
    pub class: usize,
    pub scores: [i64; MAX_OUTPUTS],
    pub len: usize,
}

impl<'a> Model<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ModelError> {
        if bytes.len() < 8 || &bytes[..4] != b"BRM1" {
            return Err(ModelError::Header);
        }
        let (inputs, hidden, outputs, shift) =
            (bytes[4] as usize, bytes[5] as usize, bytes[6] as usize, bytes[7]);
        if !(1..=MAX_INPUTS).contains(&inputs)
            || !(1..=MAX_HIDDEN).contains(&hidden)
            || !(1..=MAX_OUTPUTS).contains(&outputs)
        {
            return Err(ModelError::Dimensions);
        }
        if shift > 31 {
            return Err(ModelError::Shift);
        }
        let a = 8 + 4 * hidden;
        let b = a + hidden * inputs;
        let c = b + 4 * outputs;
        let end = c + outputs * hidden;
        if bytes.len() != end {
            return Err(ModelError::Length);
        }
        Ok(Self {
            inputs, hidden, outputs, shift,
            hidden_bias: &bytes[8..a],
            hidden_weights: &bytes[a..b],
            output_bias: &bytes[b..c],
            output_weights: &bytes[c..end],
        })
    }

    pub fn inputs(self) -> usize { self.inputs }
    pub fn hidden(self) -> usize { self.hidden }
    pub fn outputs(self) -> usize { self.outputs }

    pub fn predict(self, input: &[i8]) -> Result<Prediction, ModelError> {
        if input.len() != self.inputs {
            return Err(ModelError::InputCount);
        }
        let mut activations = [0i8; MAX_HIDDEN];
        for (i, out) in activations[..self.hidden].iter_mut().enumerate() {
            let row = &self.hidden_weights[i * self.inputs..][..self.inputs];
            let sum = dot(bias(self.hidden_bias, i), row, input);
            *out = (sum >> self.shift).clamp(0, 127) as i8;
        }
        let mut result = Prediction { class: 0, scores: [0; MAX_OUTPUTS], len: self.outputs };
        for i in 0..self.outputs {
            let row = &self.output_weights[i * self.hidden..][..self.hidden];
            let score = dot(bias(self.output_bias, i), row, &activations[..self.hidden]);
            result.scores[i] = score;
            // Stable tie-break: lowest class index wins.
            if score > result.scores[result.class] {
                result.class = i;
            }
        }
        Ok(result)
    }
}

fn bias(bytes: &[u8], index: usize) -> i64 {
    i32::from_le_bytes(bytes[index * 4..][..4].try_into().unwrap()) as i64
}

fn dot(bias: i64, weights: &[u8], values: &[i8]) -> i64 {
    weights.iter().zip(values).fold(bias, |acc, (&w, &v)| {
        acc + i64::from(w as i8) * i64::from(v)
    })
}

/// XOR example, hand-constructed for verification; it is not a pretrained LLM.
/// Hidden neurons calculate max(0, a-b) and max(0, b-a).
pub const DEFAULT_MODEL: &[u8] = &[
    b'B', b'R', b'M', b'1', 2, 2, 2, 0,
    0, 0, 0, 0, 0, 0, 0, 0, // hidden biases
    1, 255, 255, 1,           // hidden weights
    1, 0, 0, 0, 0, 0, 0, 0, // output biases
    0, 0, 2, 2,              // output weights
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xor_truth_table() {
        let model = Model::parse(DEFAULT_MODEL).unwrap();
        for (input, class) in [([0, 0], 0), ([0, 1], 1), ([1, 0], 1), ([1, 1], 0)] {
            assert_eq!(model.predict(&input).unwrap().class, class);
        }
        assert_eq!(model.predict(&[0, 1]).unwrap().scores[..2], [1, 2]);
        assert_eq!(model.predict(&[0]), Err(ModelError::InputCount));
    }

    #[test]
    fn parse_rejects_truncated_and_invalid_models() {
        for end in 0..DEFAULT_MODEL.len() {
            assert!(Model::parse(&DEFAULT_MODEL[..end]).is_err());
        }
        let mut data = [0; MAX_MODEL_BYTES];
        data[..DEFAULT_MODEL.len()].copy_from_slice(DEFAULT_MODEL);
        assert!(matches!(Model::parse(&data), Err(ModelError::Length)));
        data[4] = 0;
        assert!(matches!(Model::parse(&data), Err(ModelError::Dimensions)));
        data[4] = 2;
        data[7] = 32;
        assert!(matches!(Model::parse(&data), Err(ModelError::Shift)));
    }

    #[test]
    fn wide_accumulator_and_relu_saturation() {
        let mut data = [0u8; 18];
        data[..8].copy_from_slice(b"BRM1\x01\x01\x01\x00");
        data[8..12].copy_from_slice(&i32::MAX.to_le_bytes());
        data[12] = 127;
        data[13..17].copy_from_slice(&i32::MAX.to_le_bytes());
        data[17] = 127;
        let prediction = Model::parse(&data).unwrap().predict(&[127]).unwrap();
        assert_eq!(prediction.scores[0], i32::MAX as i64 + 127 * 127);
    }
}
