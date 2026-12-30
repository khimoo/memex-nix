mod annotations;
mod contents;
mod desk;
mod export;
mod icons;
mod ink;
mod legacy;
mod minimap;
mod notebook;
mod pages;
mod pdf;
mod place;
mod stack;
mod store;
mod view;
mod window;

fn main() {
    let args = std::env::args_os().skip(1).map(Into::into).collect();
    if let Err(error) = window::run(args) {
        eprintln!("机を開けませんでした。{error}");
        std::process::exit(1);
    }
}
