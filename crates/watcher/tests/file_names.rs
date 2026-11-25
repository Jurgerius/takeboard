//! Table-driven parser test over `tests/fixtures/file_names.csv`.

use watcher::name::{ParsedName, parse};

#[test]
fn fixtures() {
    let csv = include_str!("fixtures/file_names.csv");
    let mut checked = 0;
    for (i, line) in csv.lines().enumerate() {
        if line.starts_with('#') || line.starts_with("file_name,") || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        assert!(
            cols.len() >= 5,
            "line {}: expected at least 5 columns",
            i + 1
        );
        let (file, kind, track, take, channel) = (cols[0], cols[1], cols[2], cols[3], cols[4]);
        let channel = (!channel.is_empty()).then(|| channel.to_string());
        let got = parse(file);
        match kind {
            "take" => {
                let ParsedName::Take(t) = &got else {
                    panic!("{file}: expected take, got {got:?}")
                };
                assert_eq!(t.track, track, "{file}: track");
                assert_eq!(t.take, take.parse::<u32>().unwrap(), "{file}: take");
                assert_eq!(t.channel, channel, "{file}: channel");
            }
            "clip" => {
                let ParsedName::EditClip {
                    track: tr,
                    take: tk,
                    ..
                } = &got
                else {
                    panic!("{file}: expected edit clip, got {got:?}")
                };
                assert_eq!(tr, track, "{file}: track");
                assert_eq!(*tk, take.parse::<u32>().unwrap(), "{file}: take");
            }
            "other" => assert_eq!(got, ParsedName::Other, "{file}"),
            k => panic!("line {}: unknown kind {k}", i + 1),
        }
        checked += 1;
    }
    assert!(checked >= 10);
}
