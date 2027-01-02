//! The network as the trainer sees it, and its translation into a file for the
//! engine.

use adapter::memory::ZeroedBox;
use ateed::inputs::{self, AREA_INPUTS, KING_AREAS, RELATION_INPUTS, SQUARE_INPUTS, View};
use ateed::network::{
    CENTIPAWNS, Evaluator, FIRST_ONE, OUTPUTS, SECOND, SECOND_ONE, THIRD, WIDTH, Weights,
    output_set,
};
use bullet_trainer::model::{
    DenseInput, InitSettings, ModelDefinition, ModelInputs, ModelInputsMapper, ModelWeights,
    SparseInput,
};
use bullet_trainer::optimiser::adam::AdamWParams;
use position::Squares;

use crate::record::Record;

/// Far more than positions from play have. Any further ones are left out.
pub const MOST_RELATIONS: usize = 128;
const MOST_PIECES: usize = 32;

/// How much a score in centipawns is worth, as the chance to win plus half the
/// chance to draw. Teacher and network are compared on this scale.
const WIN_OFFSET: f32 = 285.0;
const WIN_SCALE: f32 = 295.0;
/// Errors count with this power, so that large ones matter more.
const ERROR_POWER: f32 = 2.5;
/// Weight of the average activation, which keeps the first layer sparse and
/// with it the engine fast.
const ACTIVITY_COST: f32 = 0.005;

type Inputs = (
    (
        (((SparseInput, SparseInput), SparseInput), SparseInput),
        SparseInput,
    ),
    DenseInput<f32>,
);

pub fn inputs() -> ModelInputs<Inputs> {
    ModelInputs::default()
        .add_sparse("own/squares", (SQUARE_INPUTS, 1), MOST_PIECES)
        .add_sparse("their/squares", (SQUARE_INPUTS, 1), MOST_PIECES)
        .add_sparse("own/relations", (RELATION_INPUTS, 1), MOST_RELATIONS)
        .add_sparse("their/relations", (RELATION_INPUTS, 1), MOST_RELATIONS)
        .add_sparse("set", (OUTPUTS, 1), 1)
        .add_dense("target", (1, 1))
}

pub fn definition() -> ModelDefinition {
    ModelDefinition::build(
        &inputs(),
        |builder, (((((own_squares, their_squares), own_relations), their_relations), set), target)| {
            let relations = builder.new_affine("relations/", RELATION_INPUTS, WIDTH);
            relations.init_with_effective_input_size(MOST_PIECES);
            // What a piece on a square means wherever the king is.
            let common = builder.new_weights("common", (WIDTH, AREA_INPUTS), InitSettings::Zeroed);
            let spread = InitSettings::Normal {
                mean: 0.0,
                stdev: (2.0 / MOST_PIECES as f32).sqrt(),
            };
            let squares = builder.new_weights("squares", (WIDTH, SQUARE_INPUTS), spread)
                + common.repeat(KING_AREAS);
            let second = builder.new_affine("second/", WIDTH, OUTPUTS * SECOND);
            let third = builder.new_affine("third/", 2 * SECOND, OUTPUTS * THIRD);
            let last = builder.new_affine("last/", THIRD, OUTPUTS);

            let side = |on_squares, related| {
                let half = |start, end| {
                    let sums = relations.slice(start, end).forward(related)
                        + squares.slice_rows(start, end).matmul(on_squares);
                    sums.crelu()
                };
                half(0, WIDTH / 2) * half(WIDTH / 2, WIDTH)
            };
            let first = side(own_squares, own_relations).concat(side(their_squares, their_relations));
            let activity = first.reduce_sum_rows() / WIDTH as f32;

            let sums = second.forward(first).select(set);
            let sums = third
                .forward(sums.concat(sums.abs_pow(2.0)).crelu())
                .select(set);
            let output = last.forward(sums.crelu()).select(set);

            let expected = {
                let value = output * (CENTIPAWNS / WIN_SCALE);
                let offset = WIN_OFFSET / WIN_SCALE;
                0.5 * (1.0 + (value - offset).sigmoid() - (-value - offset).sigmoid())
            };
            let error = expected.power_error(target, ERROR_POWER);
            let loss = error + ACTIVITY_COST * activity;
            (
                Some(loss.reduce_sum_batch()),
                vec![("output".to_owned(), output)],
            )
        },
    )
}

/// Limits that keep every weight inside its integer type in the engine.
pub fn limits() -> [(&'static str, AdamWParams); 4] {
    let limit = |most: f32| AdamWParams {
        min_weight: -most,
        max_weight: most,
        ..AdamWParams::default()
    };
    [
        // Their sum, and 32 of those sums, stay far inside 16 bits.
        ("common", limit(0.99)),
        ("squares", limit(0.99)),
        ("relations/w", limit(127.0 / FIRST_ONE as f32)),
        ("second/w", limit(127.0 / SECOND_ONE as f32)),
    ]
}

/// The chance to win plus half the chance to draw for a score.
pub fn expectation(score: f32) -> f32 {
    let sigmoid = |x: f32| 1.0 / (1.0 + (-x).exp());
    let wins = sigmoid((score - WIN_OFFSET) / WIN_SCALE);
    let losses = sigmoid((-score - WIN_OFFSET) / WIN_SCALE);
    0.5 * (1.0 + wins - losses)
}

pub fn target(record: &Record, result_share: f32) -> f32 {
    let result = f32::from(record.result + 1) / 2.0;
    let score = expectation(f32::from(record.score));
    result_share * result + (1.0 - result_share) * score
}

/// Average error of a finished network, measured as in training but with the
/// engine's own arithmetic and without the cost of activity.
pub fn error(weights: &Weights, records: &[Record], result_share: f32, threads: usize) -> f64 {
    let part = |records: &[Record]| {
        let mut evaluator = None;
        let errors = records.iter().map(|record| {
            let position = record.position();
            let evaluator = evaluator.get_or_insert_with(|| Evaluator::with(weights, &position, 0));
            evaluator.reset(&position);
            let value = expectation(evaluator.evaluate() as f32);
            f64::from(
                (value - target(record, result_share))
                    .abs()
                    .powf(ERROR_POWER),
            )
        });
        errors.sum::<f64>()
    };
    let size = records.len().div_ceil(threads.max(1)).max(1);
    let total: f64 = std::thread::scope(|scope| {
        let parts: Vec<_> = records
            .chunks(size)
            .map(|records| scope.spawn(move || part(records)))
            .collect();
        let sums = parts
            .into_iter()
            .map(|part| part.join().unwrap_or(f64::NAN));
        sums.sum()
    });
    total / records.len().max(1) as f64
}

/// Fills one position into the buffers of a batch. `result_share` says how much
/// the game's result counts against the teacher's score.
pub fn mapper(result_share: f32) -> ModelInputsMapper<Record> {
    ModelInputsMapper::build(
        &inputs(),
        move |record: &Record,
              _,
              (((((own_squares, their_squares), own_relations), their_relations), set), target)| {
            let position = record.position();
            let us = position.side();
            for (side, squares, relations) in [
                (us, own_squares, own_relations),
                (!us, their_squares, their_relations),
            ] {
                let view = View::of(position.king(side), side);
                let mut slots = squares.iter_mut();
                for square in Squares(position.occupied()) {
                    if let (Some(piece), Some(slot)) = (position.piece_on(square), slots.next()) {
                        *slot = view.piece(piece, square) as i32;
                    }
                }
                end_list(slots);
                let mut slots = relations.iter_mut();
                inputs::relations(&position, view, |input| {
                    if let Some(slot) = slots.next() {
                        *slot = input as i32;
                    }
                });
                end_list(slots);
            }
            set[0] = output_set(position.occupied().count_ones()) as i32;
            target[0] = self::target(record, result_share);
        },
    )
}

/// A negative number ends a list that is not full.
fn end_list<'a>(mut unused: impl Iterator<Item = &'a mut i32>) {
    if let Some(slot) = unused.next() {
        *slot = -1;
    }
}

/// Rounds the trained weights to the numbers the engine computes with.
pub fn export(trained: &ModelWeights) -> ZeroedBox<Weights> {
    let values = |name: &str| trained.get(name).values.f32();
    let whole = |value: f32, one: i32| (value * one as f32).round();
    let mut network = Weights::zeroed();
    let weights = &mut *network;

    // The trainer keeps the weights of one input next to each other.
    let common = values("common");
    let squares = values("squares").as_chunks::<WIDTH>().0;
    for (input, (row, trained)) in weights.squares.iter_mut().zip(squares).enumerate() {
        let common = &common[input % AREA_INPUTS * WIDTH..][..WIDTH];
        for ((weight, own), common) in row.0.iter_mut().zip(trained).zip(common) {
            *weight = whole(own + common, FIRST_ONE) as i16;
        }
    }
    let relations = values("relations/w").as_chunks::<WIDTH>().0;
    for (row, trained) in weights.relations.iter_mut().zip(relations) {
        for (weight, trained) in row.0.iter_mut().zip(trained) {
            *weight = whole(*trained, FIRST_ONE).clamp(-127.0, 127.0) as i8;
        }
    }
    for (weight, trained) in weights.bias.0.iter_mut().zip(values("relations/b")) {
        *weight = whole(*trained, FIRST_ONE) as i16;
    }

    let second = values("second/w").as_chunks::<{ OUTPUTS * SECOND }>().0;
    for (input, trained) in second.iter().enumerate() {
        for (output, trained) in trained.iter().enumerate() {
            let group = &mut weights.second.0[output / SECOND][input / 4];
            group[output % SECOND * 4 + input % 4] =
                whole(*trained, SECOND_ONE).clamp(-127.0, 127.0) as i8;
        }
    }
    let third = values("third/w").as_chunks::<{ OUTPUTS * THIRD }>().0;
    for (input, trained) in third.iter().enumerate() {
        for (set, trained) in trained.as_chunks::<THIRD>().0.iter().enumerate() {
            weights.third.0[set][input] = *trained;
        }
    }
    let last = values("last/w").as_chunks::<OUTPUTS>().0;
    for (input, trained) in last.iter().enumerate() {
        for (set, trained) in trained.iter().enumerate() {
            weights.last.0[set][input] = *trained;
        }
    }
    let biases = [
        (weights.second_bias.0.as_flattened_mut(), "second/b"),
        (weights.third_bias.0.as_flattened_mut(), "third/b"),
        (&mut weights.last_bias.0, "last/b"),
    ];
    for (target, name) in biases {
        target.copy_from_slice(values(name));
    }
    network
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binpack::Sample;
    use ateed::network::PRODUCT_SHIFT;
    use bullet_trainer::run::{DefaultDevice, HostPool};
    use position::{Move, Position};

    const FENS: [&str; 5] = [
        position::STARTPOS,
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R b - - 0 1",
        "8/5pk1/4p1p1/3pP2p/3P1P1P/2r3P1/1R4K1/8 b - - 0 1",
        "8/2P2k2/8/8/4p3/8/3P1K2/8 w - - 0 1",
        "6k1/8/8/8/8/8/1R6/K7 w - - 0 1",
    ];

    fn record(fen: &str, score: i16, result: i8) -> Record {
        let position = Position::from_fen(fen).unwrap();
        Record::new(&Sample {
            position,
            mv: Move::NONE,
            score,
            result,
            ply: 40,
            alone: false,
        })
    }

    /// The layers as they are written in `definition`, on the exact weights but
    /// with the engine's rounding of the first layer.
    fn forward(trained: &ModelWeights, inputs: &[Vec<i32>; 5]) -> f32 {
        let values = |name: &str| trained.get(name).values.f32();
        let row = |name: &str, input: usize, width: usize| &values(name)[input * width..][..width];
        let [
            own_squares,
            their_squares,
            own_relations,
            their_relations,
            set,
        ] = inputs;
        let mut first = Vec::new();
        for (squares, relations) in [
            (own_squares, own_relations),
            (their_squares, their_relations),
        ] {
            let mut sums = values("relations/b").to_vec();
            let listed = |list: &[i32]| -> Vec<usize> {
                let inputs = list.iter().take_while(|&&input| input >= 0);
                inputs.map(|&input| input as usize).collect()
            };
            let mut add = |row: &[f32]| sums.iter_mut().zip(row).for_each(|(sum, w)| *sum += w);
            for input in listed(squares) {
                add(row("squares", input, WIDTH));
                add(row("common", input % AREA_INPUTS, WIDTH));
            }
            for input in listed(relations) {
                add(row("relations/w", input, WIDTH));
            }
            let (low, high) = sums.split_at(WIDTH / 2);
            let one = FIRST_ONE as f32;
            let clipped = |value: f32| (value * one).round().clamp(0.0, one);
            // The engine keeps the product in seven bits.
            let step = (1 << PRODUCT_SHIFT) as f32;
            let products = low.iter().zip(high);
            first.extend(
                products
                    .map(|(&a, &b)| (clipped(a) * clipped(b) / step).floor() * step / (one * one)),
            );
        }
        let set = set[0] as usize;
        let layer = |name: &str, input: &[f32], width: usize| -> Vec<f32> {
            let mut sums = values(&format!("{name}/b"))[set * width..][..width].to_vec();
            for (index, value) in input.iter().enumerate() {
                let weights = &row(&format!("{name}/w"), index, OUTPUTS * width)[set * width..];
                sums.iter_mut()
                    .zip(weights)
                    .for_each(|(sum, weight)| *sum += value * weight);
            }
            sums
        };
        let clip = |value: f32| value.clamp(0.0, 1.0);
        let second = layer("second", &first, SECOND);
        let squared = second.iter().map(|value| value * value);
        let both: Vec<_> = second.iter().copied().chain(squared).map(clip).collect();
        let third: Vec<_> = layer("third", &both, THIRD).into_iter().map(clip).collect();
        layer("last", &third, 1)[0]
    }

    #[test]
    fn the_engine_computes_what_was_trained() {
        let mut trained = ModelWeights::new(&definition(), 7);
        // Within the limits training enforces, and without a rest to round off,
        // so that every difference would be a mistake.
        let ones = [FIRST_ONE, FIRST_ONE, FIRST_ONE, SECOND_ONE].map(|one| one as f32);
        for ((name, limit), one) in limits().into_iter().zip(ones) {
            let mut values = trained.get(name).values.f32().to_vec();
            for value in &mut values {
                let within = value.clamp(limit.min_weight, limit.max_weight);
                *value = (within * one).round() / one;
            }
            assert!(trained.set(name, bullet_compiler::tensor::TValue::F32(values)));
        }
        let exported = export(&trained);
        let weights = Weights::from_bytes(exported.as_bytes()).unwrap();
        let weights: &'static Weights = Box::leak(Box::new(weights));

        let records = FENS.map(|fen| record(fen, 0, 0));
        let pool = HostPool::new(DefaultDevice::new(0).unwrap());
        let batch = mapper(0.0)
            .map(&pool, &records, Default::default(), 2)
            .unwrap();
        let mut outputs = Vec::new();
        for (index, record) in records.iter().enumerate() {
            let names = [
                "own/squares",
                "their/squares",
                "own/relations",
                "their/relations",
                "set",
            ];
            let inputs = names.map(|name| {
                let buffer = batch.inputs[name].as_slice::<i32>().unwrap();
                let size = buffer.len() / records.len();
                buffer[index * size..][..size].to_vec()
            });
            let expected = forward(&trained, &inputs) * CENTIPAWNS;
            let position = record.position();
            let value = Evaluator::with(weights, &position, 0).evaluate();
            let error = (value as f32 - expected).abs();
            assert!(error < 1.1, "{value} instead of {expected}");
            outputs.push(value);
        }
        outputs.dedup();
        assert!(outputs.len() > 3, "{outputs:?}");
    }

    #[test]
    fn targets_mix_score_and_result() {
        let records = [
            record(FENS[0], 0, 1),
            record(FENS[0], 300, -1),
            record(FENS[0], -300, 0),
        ];
        let pool = HostPool::new(DefaultDevice::new(0).unwrap());
        let targets = |share: f32| {
            let batch = mapper(share)
                .map(&pool, &records, Default::default(), 1)
                .unwrap();
            batch.inputs["target"].as_slice::<f32>().unwrap().to_vec()
        };
        let scores = targets(0.0);
        assert!((scores[0] - 0.5).abs() < 1e-6);
        assert!((scores[1] + scores[2] - 1.0).abs() < 1e-6 && scores[1] > 0.6);
        assert_eq!(targets(1.0), [1.0, 0.0, 0.5]);
    }
}
