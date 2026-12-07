// Build script for clashedge-contracts: generate the product contract
// constants (group names / built-in rule sets / rules chain) from
// product/product.json — the single product source shared with Android and
// the Windows shell (see build/product_data_gen.rs).

mod product_data_gen {
    include!("build/product_data_gen.rs");
}

fn main() {
    let manifest =
        std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let product_json = manifest.join("../../product/product.json");
    println!("cargo:rerun-if-changed=../../product/product.json");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    product_data_gen::generate_product_data(&out_dir, &product_json)
        .expect("generate product_data.rs");
}
