use hebi::source::MemorySource;

pub fn document(objects: &[&str]) -> MemorySource {
    let mut pdf = String::from("%PDF-1.7\n");
    let mut offsets = String::new();
    for (i, value) in objects.iter().enumerate() {
        offsets.push_str(&format!("{:010} 00000 n\r\n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{value}\nendobj\n", i + 1));
    }
    let xref = pdf.len();
    let size = objects.len() + 1;
    pdf.push_str(&format!("xref\n0 {size}\n0000000000 65535 f\r\n{offsets}trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n"));
    MemorySource::new(pdf.into_bytes())
}
