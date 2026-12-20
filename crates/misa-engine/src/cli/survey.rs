const SURVEY_URL: &str = "https://misa.invalid/survey";

/// Handle `misa survey` — opens the product survey in the browser.
pub async fn handle_survey_command() -> anyhow::Result<()> {
    println!();
    println!("  opening browser to the misa survey...");
    println!();
    println!("  if the browser didn't open, visit:");
    println!("  {}", SURVEY_URL);
    println!();

    super::browser::open_browser(SURVEY_URL);

    Ok(())
}
