//! Razorpay's checkout only runs in a browser. The app serves that one page from this PC, so payment needs no
//! website: it shows the checkout and nothing else. The app learns of the payment from the Platform, not the page.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use crate::platform::Order;

const SERVE_FOR: Duration = Duration::from_secs(15 * 60);

fn page(order: &Order, title: &str) -> Result<String, String> {
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !plain(&order.key_id) || !plain(&order.gateway_order_id) || !plain(&order.currency) {
        return Err("The payment details from Ekido weren't usable.".into());
    }
    let options = serde_json::json!({
        "key": order.key_id,
        "order_id": order.gateway_order_id,
        "amount": order.amount_paise,
        "currency": order.currency,
        "name": "Ekido",
        "description": title,
        "theme": { "color": "#FE5000" },
    })
    .to_string()
    // Nothing inside the JSON may close the script tag.
    .replace('<', "\\u003c");
    Ok(format!(
        r#"<!doctype html><meta charset="utf-8"><title>Ekido payment</title>
<style>body{{font:16px "Segoe UI",sans-serif;color:#131e29;text-align:center;margin-top:18vh}}
button{{font:inherit;background:#fe5000;color:#fff;border:0;border-radius:12px;padding:12px 28px;cursor:pointer}}</style>
<h2>Ekido payment</h2><p id="say">Opening Razorpay…</p><button id="again">Pay</button>
<script src="https://checkout.razorpay.com/v1/checkout.js"></script>
<script>
const say = t => document.getElementById("say").textContent = t;
const options = {options};
options.handler = () => {{ say("Payment done. Go back to the Ekido app."); document.getElementById("again").remove(); }};
function pay() {{
  if (!window.Razorpay) return say("Couldn't load Razorpay. Check your connection and reload.");
  say("Pay in the Razorpay window.");
  new Razorpay(options).open();
}}
document.getElementById("again").onclick = pay;
pay();
</script>"#
    ))
}

/// Serves the checkout page on this PC only, and returns its address.
pub fn serve(order: &Order, title: &str) -> Result<String, String> {
    let body = page(order, title)?;
    let failed = |e: std::io::Error| format!("Couldn't open the payment page: {e}");
    let listener = TcpListener::bind("127.0.0.1:0").map_err(failed)?;
    listener.set_nonblocking(true).map_err(failed)?;
    let port = listener.local_addr().map_err(failed)?.port();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    thread::spawn(move || {
        let until = Instant::now() + SERVE_FOR;
        while Instant::now() < until {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.read(&mut [0; 2048]);
                    let _ = stream.write_all(response.as_bytes());
                }
                Err(_) => thread::sleep(Duration::from_millis(200)),
            }
        }
    });
    Ok(format!("http://localhost:{port}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(key: &str) -> Order {
        Order {
            order_id: "o1".into(),
            gateway_order_id: "order_Abc".into(),
            key_id: key.into(),
            amount_paise: 100,
            currency: "INR".into(),
        }
    }

    #[test]
    fn the_page_holds_only_checked_values() {
        let html = page(&order("rzp_test_1"), "</script><b>").unwrap();
        assert!(html.contains("rzp_test_1") && !html.contains("</script><b>"));
        assert!(page(&order("x\"};alert(1)//"), "t").is_err());
    }

    #[test]
    fn the_page_is_served_on_this_pc() {
        let url = serve(&order("rzp_test_1"), "Training").unwrap();
        let body = ureq::get(&url).call().unwrap().into_string().unwrap();
        assert!(body.contains("order_Abc"));
    }
}
