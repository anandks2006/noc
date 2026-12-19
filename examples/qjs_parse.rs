use rquickjs::{CatchResultExt, CaughtError, Context, Module, Runtime};

fn main() {
    let path = std::env::args().nth(1).expect("usage: qjs_parse <file>");
    let source = std::fs::read_to_string(&path).expect("read source");
    let rt = Runtime::new().expect("runtime");
    let ctx = Context::full(&rt).expect("context");
    ctx.with(
        |ctx| match Module::declare(ctx.clone(), "repro", source).catch(&ctx) {
            Ok(_) => println!("OK"),
            Err(e) => {
                println!("ERR {e}");
                if let CaughtError::Exception(ex) = &e {
                    println!("message={:?}", ex.message());
                    println!("stack={:?}", ex.stack());
                    if let Some(obj) = Some(ex.as_object()) {
                        for key in ["name", "fileName", "lineNumber", "columnNumber"] {
                            if let Ok(Some(v)) = obj.get::<_, Option<String>>(key) {
                                println!("{key}={v:?}");
                            }
                        }
                    }
                }
            }
        },
    );
}
