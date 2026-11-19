# GM ticket age signed-zero compatibility

The frozen integration app test binary at source `b1e3d2e2` (SHA-256
`b8c4594b90f38ec9f29c12ed0c349f351e8597fd196600937a097a944a3630b6`)
fails `ui_gm_ticket::tests::a_negative_ticket_age_reaches_lua_as_zero`:
the `-0.0f32` input produces positive-zero f64 bits instead of `0x8000000000000000`.
The earlier negative-finite-to-positive-zero and NaN assertions pass. The positive
`2.0` assertion follows the failure and was not executed in that original run.

The source `ui_gm_ticket.rs` is byte-identical to pinned Everwood `0c15de46`
(Git blob `6887449635e986f439ce45dd891571750838eb9b`). Its explicit
`if age < 0.0 { 0.0 } else { age }` intends to preserve negative zero, as the
native `0x5e4568` comparison does. The optimized app binary instead contains:

```text
4ed928f movss  0x18(%r13),%xmm1
4ed9295 xorps  %xmm2,%xmm2
4ed9298 movaps %xmm1,%xmm3
4ed929b cmpless %xmm2,%xmm3
4ed92a0 andnps %xmm1,%xmm3
4ed92a6 cvtss2sd %xmm3,%xmm1
```

The less-or-equal mask clears either zero sign; unordered NaNs pass. This is
observed optimized behavior, not evidence of a Keldurn packet change or proof
that an older compiler produced different code.

The workaround tests the f32 IEEE bit range `0x80000001..=0xff800000`:
negative nonzero subnormals, finite numbers and negative infinity become positive
zero. Both zero signs, positive values and either NaN sign remain untouched
before normal f32-to-f64 conversion. No wire or unrelated ticket field changes.

An isolated project-local `rustc -C opt-level=3` smoke program using the exact
production clamp passed 12 input-bit cases, including both zero signs, negative
subnormal/finite/infinity, positive values/infinity, and positive/negative quiet
and signaling NaN bit patterns. Existing app assertions are retained and extended
with boundary cases; their coordinated optimized app run remains required.
