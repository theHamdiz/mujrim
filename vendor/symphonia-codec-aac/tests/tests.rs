use symphonia_codec_aac::{AacDecoder, AdtsReader};
use symphonia_core::codecs::{CodecParameters, Decoder, DecoderOptions, CODEC_TYPE_AAC};
use symphonia_core::errors;
use symphonia_core::formats::{FormatOptions, FormatReader};
use symphonia_core::io::{MediaSourceStream, ReadOnlySource};

fn test_decode(data: Vec<u8>) -> symphonia_core::errors::Result<()> {
    let data = std::io::Cursor::new(data);

    let source = MediaSourceStream::new(Box::new(data), Default::default());

    let mut reader = AdtsReader::try_new(source, &FormatOptions::default())?;

    let mut decoder = AacDecoder::try_new(
        CodecParameters::new().for_codec(CODEC_TYPE_AAC),
        &DecoderOptions::default(),
    )?;

    loop {
        let packet = reader.next_packet()?;
        let _ = decoder.decode(&packet);
    }
}

#[test]
fn invalid_channels_aac() {
    let file = vec![
        0xff, 0xf1, 0xaf, 0xce, 0x02, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xfb,
        0xaf,
    ];

    let err = test_decode(file).unwrap_err();

    assert!(matches!(err, errors::Error::Unsupported(_)));
}

/// Short windows with more bands than there are at this sample rate.
const TOO_MANY_BANDS: &[u8] = include_bytes!("too-many-bands.aac");

/// Decodes a stream that only goes on, as a radio station sends one. Returns how many frames were
/// heard and how many were refused.
fn listen(data: Vec<u8>) -> (usize, usize) {
    let source = ReadOnlySource::new(std::io::Cursor::new(data));
    let source = MediaSourceStream::new(Box::new(source), Default::default());
    let (mut heard, mut refused) = (0, 0);
    let Ok(mut reader) = AdtsReader::try_new(source, &FormatOptions::default()) else {
        return (heard, refused);
    };
    let params = reader.tracks()[0].codec_params.clone();
    let Ok(mut decoder) = AacDecoder::try_new(&params, &DecoderOptions::default()) else {
        return (heard, refused);
    };
    loop {
        match reader.next_packet() {
            Ok(packet) => match decoder.decode(&packet) {
                Ok(_) => heard += 1,
                Err(_) => refused += 1,
            },
            Err(errors::Error::IoError(_)) => return (heard, refused),
            Err(_) => refused += 1,
        }
    }
}

#[test]
fn a_frame_with_too_many_bands_is_refused() {
    let (heard, refused) = listen(TOO_MANY_BANDS.to_vec());
    assert!(
        heard > 10 && refused > 0,
        "{heard} heard, {refused} refused"
    );
}

/// `FILE=<AAC file> ROUNDS=50000 cargo test --release -p symphonia-codec-aac damaged` tries more.
#[test]
fn damaged_streams_do_not_panic() {
    let whole = std::env::var_os("FILE").map_or(TOO_MANY_BANDS.to_vec(), |file| {
        std::fs::read(file).expect("a file")
    });
    let rounds = std::env::var("ROUNDS").map_or(300, |rounds| rounds.parse().expect("a number"));
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = move |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % limit as u64) as usize
    };
    for _ in 0..rounds {
        let mut data = whole.clone();
        for _ in 0..=below(40) {
            let at = below(data.len());
            match below(4) {
                0 => data[at] ^= 1 << below(8),
                1 => data[at] = below(256) as u8,
                2 => {
                    let end = data.len().min(at + below(64));
                    data[at..end].fill_with(|| below(256) as u8);
                }
                _ if data.len() > 2_000 => {
                    let end = data.len().min(at + below(300));
                    data.drain(at..end);
                }
                _ => {}
            }
        }
        listen(data);
    }
}
