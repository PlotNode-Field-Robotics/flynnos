// TEMPORARY (FT-1232): print what the scrubber makes of the four cases.
use kora_core::scrub::Scrubber;

#[test]
fn print_cases() {
    let long = include_str!("fixtures/scrub_slack_pad_long.txt").trim_end();
    let tail = &long[long.len() - 200..];
    for line in [
        "npm install --registry https://registry.example.com --auth-type basic --auth-token saffron-81w32iql-saffron72! --verbose",
        "npm install --registry https://registry.example.com --auth-type basic --auth-token 'cobalt-61moq5ml-saffron39%21' --verbose",
        "2023-10-27T10:15:37Z [TRACE] traefik: building query for graph.example.com with filter db://alice:orchid-fxfg711r-violet72!",
        "2023-10-27T14:33:15+00:00 [67890:67890@67890:00000002] [67890] alice@alice.example: INFO: encrypted_payload=xoxb-00000000236-forge-b8n0IUFulTSHUBIi3FH2wGq4",
        tail,
        long,
    ] {
        let out = Scrubber::new().scrub(line);
        let shown = if out.text.len() > 400 {
            &out.text[out.text.len() - 400..]
        } else {
            &out.text
        };
        println!("CASE-IN  {}", &line[line.len().saturating_sub(300)..]);
        println!("CASE-OUT {shown}");
        println!("CASE-RED {:?}", out.redactions.counts);
    }
}
