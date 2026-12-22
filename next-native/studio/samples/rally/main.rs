mod lead;
mod close;
mod merge;
mod start;

fn highlights(samples: &[(u32,i32,i32)]) -> Vec<u32> {
    let mut out=vec![];
    for &(t,a,b) in samples {
        if lead::lead(a,b) && close::close(b) &&
            out.last().is_none_or(|&last| !merge::merge(last,start::start(t))) {
            out.push(start::start(t));
        }
    }
    out
}

fn main() {
    println!("{:?}",highlights(&[(4,-2,1),(9,0,1),(11,-1,6),(40,0,2)]));
}
#[test]
fn bounds(){assert_eq!(start::start(0),0);assert_eq!(start::start(7),0);assert_eq!(start::start(14),6);}
#[test]
fn lead_changes(){assert!(lead::lead(-2,1)&&lead::lead(0,1));assert!(!lead::lead(1,2)&&!lead::lead(-1,0));}
#[test]
fn tight(){assert!(close::close(2)&&close::close(-2)&&close::close(0));assert!(!close::close(3)&&!close::close(i32::MIN));}
#[test]
fn adjacent(){assert!(merge::merge(20,15)&&merge::merge(15,20));assert!(!merge::merge(3,9)&&!merge::merge(u32::MAX,0));}
#[test]
fn composed(){assert_eq!(highlights(&[(4,-2,1),(9,0,1),(11,-1,6),(40,0,2)]),vec![0,32]);}
