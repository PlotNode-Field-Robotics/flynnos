// TEMPORARY: prints main's and the branch's output for runs of lines.
#[test]
fn dump_runs() {
    let runs: &[&[&str]] = &[
        &[
            "with secret: 'secret_key': ",
            "db_pass: Hunter2!x",
            "next line",
        ],
        &[
            "with secret: 'secret_key': ",
            "password: Abc,Def9!",
            "next line",
        ],
        &[
            "with secret: 'secret_key': ",
            "Cookie: a=1; sid=Zz9kQ4",
            "next line",
        ],
        &["with secret: \"secret_key\":", "pw: Hunter2!x", "next line"],
        &[
            "with secret: 'secret_key': ",
            "Authorization: Bearer Zz9kQ4mNp2Rt7W",
            "next line",
        ],
        &[
            "with secret: 'secret_key': ",
            "X-Api-Key: Zz9kQ4mNp2Rt7W",
            "next line",
        ],
        &[
            "with secret: 'secret_key': ",
            "plover-Nqy5 done",
            "next line",
        ],
        &["db pw=", "password: Abc,Def9!", "next line"],
        &["db pw=", "db_pass: Hunter2!x", "Zz9kQ4mNp2 done"],
        &[
            "bad credential = \"api_key\":",
            "{pass\": \"Ab0cDef9,Gh8secret-key=\"",
            "Zz9kQ4mNp2 done",
        ],
        &[
            "SIGNING_KEY=\"Wd3+aB3/xY7zQ9mL2\"db_pass: ",
            "error: pass': 'quiet4wordsecret_key: \"quiet5worddb_pass: ",
            "Zz9kQ4mNp2 done",
        ],
    ];
    for run in runs {
        let mut old = kora_core::scrub_old::Scrubber::new();
        let mut new = kora_core::scrub::Scrubber::new();
        for line in *run {
            println!("RUN-IN {line:?}");
            println!("RUN-OLD {:?}", old.clean(line));
            println!("RUN-NEW {:?}", new.clean(line));
        }
        println!("RUN-END");
    }
    panic!("RUN");
}
