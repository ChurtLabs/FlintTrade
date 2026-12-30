//! The number models: they learn, repeat to the bit, and refuse a changed file.

use flinttrade_models::ModelError;
use flinttrade_models::perpetual::TrainConfig;
use flinttrade_models::regress::NumberModel;

fn trained() -> (Vec<Vec<f64>>, Vec<f64>, NumberModel) {
    let rows: Vec<Vec<f64>> = (0..400)
        .map(|n| vec![f64::from(n % 20), f64::from(n % 7)])
        .collect();
    let targets: Vec<f64> = rows.iter().map(|row| 3.0 * row[0] - row[1]).collect();
    let names = ["a".to_owned(), "b".to_owned()];
    let model = NumberModel::train("line", &names, &rows, &targets, &TrainConfig::default())
        .expect("trains");
    (rows, targets, model)
}

#[test]
fn it_learns_and_repeats_to_the_bit() {
    let (rows, targets, model) = trained();
    let answers = model.score(&rows).expect("scores");
    let worst = answers
        .iter()
        .zip(&targets)
        .map(|(answer, target)| (answer - target).abs())
        .fold(0.0, f64::max);
    assert!(worst < 5.0, "the targets run from -6 to 57; off by {worst}");
    let (_, _, again) = trained();
    assert_eq!(model.manifest(), again.manifest());
}

#[test]
fn a_saved_model_loads_and_a_changed_one_is_refused() {
    let (rows, _, model) = trained();
    let text = model.model_json().to_owned();
    let loaded = NumberModel::load(model.manifest().clone(), text.clone()).expect("loads");
    assert_eq!(
        loaded.score(&rows).expect("scores"),
        model.score(&rows).expect("scores")
    );
    assert!(matches!(
        NumberModel::load(model.manifest().clone(), format!("{text} ")),
        Err(ModelError::DigestMismatch { .. })
    ));
}

#[test]
fn bad_rows_are_refused() {
    let (_, _, model) = trained();
    assert!(matches!(
        model.score(&[vec![1.0]]),
        Err(ModelError::RowWidth { .. })
    ));
    assert!(matches!(
        model.score(&[vec![1.0, f64::NAN]]),
        Err(ModelError::NotFinite { .. })
    ));
    let names = ["a".to_owned()];
    let config = TrainConfig::default();
    assert!(NumberModel::train("x", &names, &[[1.0]], &[f64::INFINITY], &config).is_err());
    assert!(NumberModel::train("x", &names, &[[1.0]], &[], &config).is_err());
}
