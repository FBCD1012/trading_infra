use std::process::Command;

#[test]
fn protocol_flag_reports_the_candidate_binary_protocol_without_starting_server() {
    let output = Command::new(env!("CARGO_BIN_EXE_binance_rest_gateway"))
        .arg("--protocol")
        .env("BINANCE_REST_GATEWAY_BIND", "not-a-socket-address")
        .output()
        .expect("run gateway protocol probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "binance-rest-gateway-v2"
    );
}
