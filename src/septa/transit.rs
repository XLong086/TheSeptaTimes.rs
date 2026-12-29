use crate::URL;
use anyhow::{Context, Result};
use clap::Subcommand;
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use ureq::Body;
use url::Url;

#[derive(Subcommand)]
pub enum Transit {
    /// Show live bus and trolley locations on a route
    Vehicles { route: String },
    /// List stop IDs and names on a route
    Stops { route: String },
    /// Show scheduled departures at a stop across all routes
    Schedule {
        /// ID from `tst transit stops <ROUTE>`
        #[arg(value_parser = clap::value_parser!(i32).range(1..))]
        stop_id: i32,
    },
}

#[derive(Default, Deserialize)]
struct Vehicles {
    bus: Vec<Vehicle>,
}

#[derive(Deserialize)]
struct Vehicle {
    label: String,
    lat: String,
    lng: String,
    destination: Option<String>,
    next_stop_name: Option<String>,
}

#[derive(Deserialize)]
struct Stop {
    stopid: String,
    stopname: String,
}

#[derive(Deserialize)]
struct Departure {
    #[serde(rename = "DateCalender")]
    scheduled: String,
    #[serde(rename = "DirectionDesc")]
    destination: String,
    #[serde(rename = "StopName")]
    stop: String,
}

// SEPTA can return [] instead of the usual object when there is no service.
fn read_listing<T: DeserializeOwned + Default>(body: &mut Body) -> Result<T> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Listing<T> {
        Data(T),
        Empty([(); 0]),
    }

    match body.read_json()? {
        Listing::Data(data) => Ok(data),
        Listing::Empty(_) => Ok(T::default()),
    }
}

impl Transit {
    fn url(&self) -> Result<Url> {
        let (endpoint, key, value) = match self {
            Self::Vehicles { route } => ("TransitView", "route", route.clone()),
            Self::Stops { route } => ("Stops", "req1", route.clone()),
            Self::Schedule { stop_id } => ("BusSchedules", "stop_id", stop_id.to_string()),
        };
        Ok(Url::parse_with_params(
            &format!("{URL}/{endpoint}/index.php"),
            [(key, value)],
        )?)
    }

    fn rows(&self, body: &mut Body) -> Result<Vec<String>> {
        let mut rows = Vec::new();
        match self {
            Self::Vehicles { .. } => {
                for vehicle in read_listing::<Vehicles>(body)?.bus {
                    rows.push(format!(
                        "{}  ({}, {})  To {}  Next stop: {}",
                        vehicle.label,
                        vehicle.lat,
                        vehicle.lng,
                        vehicle.destination.as_deref().unwrap_or("Unknown"),
                        vehicle.next_stop_name.as_deref().unwrap_or("Unknown"),
                    ));
                }
            }
            Self::Stops { .. } => {
                for stop in body.read_json::<Vec<Stop>>()? {
                    rows.push(format!("{:<8}{}", stop.stopid, stop.stopname));
                }
            }
            Self::Schedule { .. } => {
                for (route, trips) in read_listing::<BTreeMap<String, Vec<Departure>>>(body)? {
                    for trip in trips {
                        rows.push(format!(
                            "{route:<8}{}  {} to {}",
                            trip.scheduled, trip.stop, trip.destination
                        ));
                    }
                }
            }
        }
        Ok(rows)
    }

    pub fn run(&self) -> Result<()> {
        let mut response = ureq::get(self.url()?.as_str())
            .call()
            .context("Failed to get bus and trolley data")?;
        let rows = self
            .rows(response.body_mut())
            .context("Failed to read bus and trolley data")?;
        if rows.is_empty() {
            println!("No results for this route or stop.");
        }
        for row in rows {
            println!("{row}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Commands};
    use clap::Parser;

    fn command(args: &str) -> Transit {
        let Commands::Transit(command) = Cli::try_parse_from(args.split_whitespace()).unwrap().command else {
            panic!("expected a transit command")
        };
        command
    }

    #[test]
    fn vehicles_encode_the_route_and_handle_missing_stops() {
        let cmd = command("tst transit vehicles A&B");
        assert_eq!(
            cmd.url().unwrap().as_str(),
            format!("{URL}/TransitView/index.php?route=A%26B")
        );
        let mut body =
            Body::builder().data(r#"{"bus":[{"label":"42","lat":"39.9","lng":"-75.1","destination":"Park"}]}"#);
        assert_eq!(
            cmd.rows(&mut body).unwrap(),
            ["42  (39.9, -75.1)  To Park  Next stop: Unknown"]
        );
        assert!(cmd.rows(&mut Body::builder().data("[]")).unwrap().is_empty());
        assert!(
            cmd.rows(&mut Body::builder().data(r#"{"error":"bad request"}"#))
                .is_err()
        );
    }

    #[test]
    fn stops_keep_separate_ids_for_the_same_name() {
        let cmd = command("tst transit stops T4");
        assert_eq!(cmd.url().unwrap().as_str(), format!("{URL}/Stops/index.php?req1=T4"));
        let mut body = Body::builder().data(r#"[{"stopid":"1","stopname":"Park"},{"stopid":"2","stopname":"Park"}]"#);
        assert_eq!(cmd.rows(&mut body).unwrap(), ["1       Park", "2       Park"]);
    }

    #[test]
    fn schedule_includes_every_route_at_the_stop() {
        let cmd = command("tst transit schedule 42");
        assert_eq!(
            cmd.url().unwrap().as_str(),
            format!("{URL}/BusSchedules/index.php?stop_id=42")
        );
        let mut body = Body::builder().data(
            r#"{
            "A":[{"StopName":"Park","DateCalender":"10:30 am","DirectionDesc":"Market"}],
            "17":[{"StopName":"Park","DateCalender":"10:20 am","DirectionDesc":"Center"}]
        }"#,
        );
        assert_eq!(
            cmd.rows(&mut body).unwrap(),
            ["17      10:20 am  Park to Center", "A       10:30 am  Park to Market"]
        );
        assert!(Cli::try_parse_from(["tst", "transit", "schedule", "0"]).is_err());
    }
}
