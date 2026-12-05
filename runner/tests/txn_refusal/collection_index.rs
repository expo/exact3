refusal_fields!(SizeIndex {
    order,
    positions,
    rows,
    ends,
    tree,
    estimate,
    epoch,
    next_generation,
    trailing,
    leading,
    gap,
    journal,
    rebuilds,
    anchor_key_visits
});
refusal_fields!(RowHeight {
    height,
    generation,
    measured_epoch
});
refusal_fields!(MeasurementToken { epoch, generation });
refusal_fields!(SumTree {
    sums,
    measured,
    base,
    head,
    len,
    zeros,
    visits
});
