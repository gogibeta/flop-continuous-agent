//! Expanded prompt pool for multi-turn FLOP sessions (48 initial
//! tasks + 24 follow-up templates). Drop-in replacement for the
//! 18-entry PROMPT_POOL in guards.rs, plus topics, follow-ups and
//! selection helpers. Generated from prompts_data.py by gen.py;
//! edit the data file and regenerate rather than hand-editing.
//!
//! Sizing rationale (live-verified constraints, see
//! prompts/session-prompts.md): max_tokens stays 1536 per turn;
//! ~3500-word input prompts hang miner close and strand escrow.
//! These inputs are 145-206 words (max ~330 est. tokens at
//! chars/4), 3x richer than the old ~52-word templates, while
//! requested outputs stay 900-1200 words so a reply fits 1536
//! tokens without routine truncation. Every prompt is a distinct
//! real job with its own scenario, deliverable and constraints;
//! no shared template sentence, opening, or closing checklist.

/// Initial-turn tasks. Same name/type as the old pool, so existing
/// `PROMPT_POOL[idx].to_string()` call sites keep working.
pub const PROMPT_POOL: [&str; 48] = [
    // state-channel settlement for decentralized inference (asks ~1200 words out, 202 words in)
    r#"I am designing settlement for a network where a buyer opens a channel with an inference provider, escrows funds once, then pays per generated token over a session lasting up to twenty minutes. Write a design note of about 1,200 words that I could hand to an engineer. Start from the threat model: either side may go offline mid-session, replay an old state, or dispute how many tokens were actually delivered. Explain how signed cumulative vouchers and monotonic nonces prevent double-spending of the escrow, how a dispute window should be sized when chain finality takes minutes but sessions end in seconds, and what happens to in-flight work when a channel times out. Compare hash-time-locked contracts with a simpler voucher-plus-challenge scheme on capital lockup, on-chain transactions per session, and griefing exposure, using rough numbers for a session worth 5 units with a 0.4-unit open fee. Finish with the three failure modes you would test first and how you would test each one. Assume the chain charges a meaningful fee per transaction and that most providers are honest but some are not. Use plain language for the threat model and reserve formalism for the voucher format itself, which you should sketch field by field."#,
    // verifiable compute and inference metering (asks ~1150 words out, 178 words in)
    r#"A peer-to-peer GPU network pays strangers for LLM inference, but the buyer cannot rerun every request to check the answer. In about 1,150 words, evaluate the practical options for keeping providers honest. Cover token-level metering (who counts, and what stops a provider inflating the count), cryptographic attestation from trusted hardware, optimistic verification with random spot-checks and slashing, and redundant execution with majority voting. For each option give the latency and cost overhead as a percentage, what class of cheating it actually catches, and what it misses entirely - for example a provider silently serving a smaller quantized model. Then recommend a layered design for a network of mostly consumer GPUs with no trusted hardware, and state the sampling rate and penalty size needed to make cheating unprofitable when a job pays 2 units and detection loses the provider a 50-unit bond. Your readers run GPU nodes themselves, so be concrete about what a node operator must install or prove. If you recommend slashing, address false positives: how an honest provider with a flaky connection avoids losing a bond."#,
    // mesh routing and NAT traversal for inference traffic (asks ~1100 words out, 179 words in)
    r#"Imagine 5,000 home machines offering inference, most behind NAT, some on flaky rural links, all needing to be reachable within a couple of seconds. Write roughly 1,100 words explaining how you would build discovery and routing for this mesh. Address how a new node finds peers without a central directory (DHT, gossip, or a hybrid, and what each leaks about who is online), how hole-punching and relays divide the traffic when direct connections fail, and who pays for relay bandwidth so relays do not become a free-rider bottleneck. Then turn to congestion: inference streams are long-lived and latency-sensitive, so explain backpressure, circuit breakers, and tail-latency control when a popular provider saturates. Close with a failover walkthrough: a provider dies halfway through streaming a 1,500-token answer - what does the buyer see, what is retried, and what is billed? Assume the average home uplink is 40 Mbps and that a tenth of nodes are behind carrier-grade NAT with no port forwarding possible. Say explicitly which parts of your design a central coordinator still handles, and what breaks if it disappears."#,
    // database index design for time-series workloads (asks ~1200 words out, 166 words in)
    r#"Our monitoring system ingests 200,000 metric points per second, keeps raw data for 30 days, and must answer dashboard queries over any 6-hour window in under 300 milliseconds. Write about 1,200 words of practical guidance on the storage and index design. Compare B-tree and LSM-tree engines for this write pattern, quantifying write amplification and compaction cost, and explain how time-based partitioning, delta-of-delta timestamp encoding, and dictionary compression change the arithmetic. Discuss cardinality: what breaks when a label like user_id sneaks into the series key, and how you would detect and contain it. Cover the read path too - index-only scans, rollups at 1-minute and 1-hour resolution, and cache placement. End with a concrete schema sketch and the three metrics you would alert on before users notice trouble. The team is small and cannot operate a bespoke storage engine, so favour designs built from mainstream components. Include a capacity estimate for 30 days of raw data at your assumed bytes per point, and state your compression assumption."#,
    // incident response for cascading failures (asks ~1050 words out, 167 words in)
    r#"At 02:14 a deploy makes one service retry aggressively; by 02:31 connection pools are exhausted across four teams' systems and the status page is still green. Write an incident-response playbook of about 1,050 words for exactly this shape of failure. Walk through detection when every individual alert looks like someone else's problem, deciding who commands the incident, and the first three blast-radius controls to apply before anyone understands the root cause (load shedding, retry budgets, circuit breakers, feature-flag rollback - pick and justify). Include a minute-by-minute timeline for the first hour, a template for the external status update that is honest without speculating, and how to run the postmortem so it produces systemic fixes rather than a list of people who should have been more careful. Note where blamelessness ends and accountability begins. Assume the company has forty engineers, no dedicated reliability team, and customers who notice within minutes. Distinguish what the incident commander decides alone from what needs an executive, especially around refunds and public admissions."#,
    // compiler optimization passes for a small language (asks ~1150 words out, 163 words in)
    r#"I am writing a compiler for a small statically-typed language that targets a register VM, and I want to understand which optimizations are worth implementing first. In about 1,150 words, take me through the pipeline: what intermediate representation you would choose and why SSA form makes later passes easier, then constant folding and propagation, dead-code elimination, common-subexpression elimination, loop-invariant code motion, inlining heuristics, and register allocation by graph coloring versus linear scan. For each pass give a tiny before-and-after example, the typical speedup on loop-heavy code, and one correctness trap (overflow semantics, floating-point reassociation, observable side effects). Finish with a prioritized implementation order for a solo developer with a month, and how you would test that optimizations never change program meaning - differential testing, property tests, or translation validation. Assume the language has no garbage collector and explicit memory management is out of scope. Where an optimization interacts with undefined behaviour in other languages, note how your language's rules simplify or complicate it."#,
    // threat modeling a self-hosted home server (asks ~1100 words out, 184 words in)
    r#"A home server runs a photo library, a password vault sync, a media server, and a few containers, reachable from the internet so the owner can use them while travelling. Write a threat model and hardening plan of about 1,100 words. Start by ranking realistic attackers - automated scanners, credential stuffers, a targeted thief who knows the owner travels - rather than nation-states. Map the attack surface service by service, then work through authentication (keys versus passwords, where a second factor actually helps), network segmentation between the server, laptops, and IoT devices, and the choice between exposing ports, a reverse proxy with TLS, or a mesh VPN with no open ports at all. Cover backups against ransomware, including an offline copy and a restore test schedule, plus patching cadence and the monitoring that would actually wake someone up. End with a weekend checklist ordered by risk reduced per hour spent. The owner is technical but busy, with perhaps two hours a month for maintenance. Prioritize ruthlessly: anything requiring weekly attention should be automated or dropped, and say what residual risk remains after your plan."#,
    // designing a rate limiter for a public API (asks ~1000 words out, 182 words in)
    r#"Design a rate limiter for a public API serving 40,000 requests per second across three regions, with free and paid tiers and a history of credential-stuffing bursts. In about 1,000 words, compare fixed window, sliding window, token bucket, and leaky bucket on burst tolerance, memory per key, and fairness between a single heavy client and many light ones. Explain how you would count in a distributed setting without a global lock - local counters with periodic sync, a shared store, or sharding by API key - and what error each introduces at region boundaries. Cover the response contract: status codes, Retry-After semantics, and headers that help well-behaved clients back off. Then discuss abuse that stays under the limit, such as slow scraping from many IPs, and what second layer catches it. Include rough capacity numbers for storing counters for two million keys. Assume clients range from hobbyists to a few large integrators who can negotiate custom limits. Address clock skew between regions, and what the limiter should do when its own counter store is unavailable - fail open or closed, per tier."#,
    // migrating a monolith to modular services (asks ~1200 words out, 174 words in)
    r#"A seven-year-old monolith handles billing, inventory, and shipping for a mid-size retailer; deploys take an hour and every change risks breaking checkout. Write a migration plan of about 1,200 words that avoids a big-bang rewrite. Explain how you would find module boundaries from data ownership and change history rather than from the org chart, then sequence the extraction using the strangler pattern, starting with the module you would pick first and why. Detail the data problem: splitting shared tables, dual writes versus change-data-capture, and keeping transactions consistent when an order spans two services. Cover contract testing, deployment sequencing, feature flags, and a rollback plan for each stage that does not require restoring a database backup. Finish with the signals that tell you the migration is paying off, and the point at which you would stop and keep a well-factored monolith instead. The monolith is one deployable with one database and a team of twelve. Be realistic about parallel running costs, and identify which parts you would deliberately never extract because the coupling is inherent."#,
    // BFT consensus and finality gadgets (asks ~1150 words out, 168 words in)
    r#"Explain, in about 1,150 words, how Byzantine-fault-tolerant consensus actually reaches finality, aimed at an engineer who knows how a blockchain produces blocks but not why some blocks can never be reverted. Contrast longest-chain rules with BFT voting: quorum sizes, why two-thirds honest stake or nodes is the threshold, and what safety and liveness each guarantee when the network partitions. Walk through a two-round voting protocol step by step with a small example of seven validators, one of them equivocating, and show how the equivocation is detected and punished. Then discuss finality gadgets layered on a chain that also has a fork-choice rule, validator set rotation, and the cost of finality in latency and message complexity as the validator count grows from dozens to thousands. End with the failure mode that still keeps protocol designers awake. Your reader is comfortable with hashing and signatures but not with distributed-systems proofs. Keep the mathematics at the level of counting quorums, and be explicit about the synchrony assumptions each guarantee secretly needs."#,
    // LLM inference serving: batching and KV cache (asks ~1200 words out, 165 words in)
    r#"You run inference for a 14-billion-parameter model on a single 24 GB GPU and must serve twenty concurrent chat users with acceptable first-token latency. Write about 1,200 words on how modern serving systems pull this off. Explain continuous batching versus static batching, prefill versus decode phases and why they contend for the GPU differently, and how the KV cache grows with context length - do the arithmetic for 14B parameters, 40 layers, and a 4,096-token context in fp16. Cover paged attention, prefix caching for shared system prompts, quantization to 8-bit and 4-bit with its quality and speed trade-offs, and speculative decoding. Then give a tuning recipe: maximum batch size, chunked prefill size, and admission control when the queue grows, plus the three metrics that tell you whether you are compute-bound or memory-bandwidth-bound. Assume users stream tokens and abandon slow responses, so time-to-first-token matters commercially. Note how your tuning changes for a 4B model on the same card, and where a second GPU would help least."#,
    // designing an async runtime in Rust (asks ~1100 words out, 165 words in)
    r#"Sketch the design of a small async runtime in Rust, in about 1,100 words, for someone who has used Tokio but never looked inside. Explain what a Future's poll contract really promises, why futures are inert until polled, and how Waker registration connects a task to the reactor. Design the pieces: a task queue, a timer wheel, and readiness-based I/O polling with epoll or io_uring, and show the loop that ties them together. Discuss work-stealing versus a single-threaded runtime with thread-per-core, where Send bounds bite, and the classic pitfalls - blocking the executor, holding a lock across an await point, cancellation safety when a future is dropped mid-operation. Include a short code sketch of the core executor loop and finish with what you would deliberately leave out of a first version. The audience writes production Rust and knows ownership and lifetimes. Show where unsafe code is genuinely needed, if anywhere, and how you would contain and test it. Assume Linux only; portability is a non-goal."#,
    // backup and restore strategy that survives ransomware (asks ~1050 words out, 190 words in)
    r#"A small company has 8 TB of files, databases, and VM images, one part-time IT person, and a healthy fear of ransomware. Write about 1,050 words designing a backup system that would actually save them. Start from recovery objectives - how much data loss and downtime are tolerable for each system, and why those two numbers drive everything else. Apply the 3-2-1 rule concretely, including an immutable or offline copy that ransomware running with admin rights cannot delete, and explain snapshot retention so a slow, undetected encryption three weeks ago is still recoverable. Cover database-consistent backups versus file copies, encryption and key custody so the backup does not become the leak, and bandwidth arithmetic for seeding 8 TB to cloud storage over a 200 Mbps link. Most importantly, design the restore-testing routine: what gets restored, how often, and how you prove a full bare-metal recovery works before the day you need it. Assume the budget allows one cloud storage tier but not a second site. Include a rough monthly cost estimate, and address the human factor: who holds encryption keys if the IT person leaves, and how that is documented."#,
    // SLOs, error budgets, and observability (asks ~1000 words out, 177 words in)
    r#"A team ships a customer-facing API and argues every week about whether to build features or fix reliability. Write about 1,000 words on using service-level objectives to settle that argument with data. Define SLIs that reflect user experience rather than server vanity metrics, choose targets like 99.9 percent over a rolling 30 days, and do the error-budget arithmetic: how many minutes of downtime that buys, and what burn-rate alerts catch a fast incident versus a slow leak. Explain the policy that follows - what automatically happens when the budget is exhausted, and who can override it. Then connect observability to the SLO: the logs, metrics, and traces you need to explain a budget burn within an hour, cardinality traps in metric labels, and sampling strategies that keep trace costs sane. End with how you would roll this out to a sceptical team in one quarter. Assume the API currently has dashboards full of CPU graphs and no user-facing measurement. Explain how to choose the first SLI from existing data within a week, before any new instrumentation ships."#,
    // how vaccines train the immune system (asks ~1100 words out, 163 words in)
    r#"Write an explanation of about 1,100 words, for a curious adult with no biology background, of how vaccines train the immune system. Build it in layers: first the innate system's fast, generic response and the adaptive system's slow, specific one; then antigen presentation, how B cells learn to make antibodies, and how T cells kill infected cells; then memory cells and why a second encounter is answered in days instead of weeks. Explain adjuvants, why some vaccines need boosters as immunity wanes, and why a vaccine against a respiratory virus may prevent severe disease better than it prevents infection. Cover herd effects with a simple numerical example using a reproduction number, and be honest about what vaccines cannot do. Use one running analogy if it helps, but flag where the analogy breaks down. Avoid both alarmism and complacency: quantify side effects honestly alongside disease risks, and explain how safety monitoring detects rare events after rollout when trials were too small to see them."#,
    // ocean tides and coastal flooding (asks ~1050 words out, 175 words in)
    r#"Why does one coast get a 15-metre tide while another, a few hundred kilometres away, barely notices the sea move? Answer in about 1,050 words. Start with the Moon's differential gravity and the two tidal bulges, then explain why the simple picture fails: continents block the bulge, basins resonate at their natural period, and amphidromic points rotate the tide around them. Connect this to the Bay of Fundy, the Mediterranean, and a mixed semidiurnal coast. Then turn practical: how tide tables are actually computed from harmonic constituents, how storm surge stacks on top of astronomical tide to produce coastal flooding, and how sea-level rise changes the return period of a flood that used to be a once-a-century event. Finish with the engineering options - barriers, raised land, managed retreat - and the trade-offs a coastal city weighs. Assume the reader lives on a coast and wants to know what to ask their local council. Explain the difference between a one-in-a-hundred-year flood and a flood with a one percent annual chance, because the confusion changes decisions."#,
    // soil health and regenerative agriculture (asks ~1100 words out, 165 words in)
    r#"A farmer with 200 hectares of tired, compacted soil wants to rebuild it without bankrupting the farm during the transition. Write about 1,100 words of grounded advice. Explain what soil health actually consists of - structure, organic matter, microbial and fungal networks, water infiltration - and how each is measured, from a spade test to lab carbon analysis, with the caveats about carbon measurement error. Work through the main levers: cover crops and their species choices, reduced tillage, diverse rotations, integrating livestock, and precision nutrient application, giving expected timelines in years rather than seasons and the yield dip to budget for. Address the economics honestly: input savings, possible premiums, and where regenerative claims outrun the evidence. End with a five-year transition sequence for one field, and the indicators that would tell the farmer it is working. The farmer sells into commodity markets and cannot rely on a price premium. Include soil-testing frequency and cost, and warn against buying biological inoculant products whose evidence is thin."#,
    // how GPS positioning actually works (asks ~1000 words out, 156 words in)
    r#"Explain how GPS determines position, in about 1,000 words, precisely enough that a reader could sanity-check the numbers. Start with trilateration from timing signals, why four satellites are needed rather than three, and how a receiver clock error of one microsecond maps to roughly 300 metres of position error. Describe what the satellites broadcast - ephemeris, almanac, clock corrections - and how the receiver finds a signal buried below the noise floor using spread-spectrum codes. Then work through the error budget: ionospheric and tropospheric delay, multipath in cities, satellite geometry and dilution of precision, and relativistic clock corrections, with the size of each effect. Finish with augmentation systems, dual-frequency receivers, and why your phone's blue dot is sometimes across the street. Assume the reader uses a phone for navigation in a dense city. Explain why the position dot sometimes jumps to a parallel street, and what sensor fusion with accelerometers and Wi-Fi adds beyond satellites alone."#,
    // the carbon cycle and climate feedbacks (asks ~1150 words out, 158 words in)
    r#"In about 1,150 words, explain the carbon cycle as a system of reservoirs and flows, and why small imbalances matter. Quantify the big reservoirs - atmosphere, oceans, soils, fossil fuels - in gigatonnes, and the annual fluxes between them, including photosynthesis, respiration, ocean uptake, and human emissions of roughly 40 gigatonnes of CO2 per year. Explain why about half of human emissions stay airborne, how ocean chemistry shifts as it absorbs CO2, and what carbonate buffering can and cannot do. Then examine feedbacks: water vapour, ice-albedo, permafrost methane, and forest dieback, distinguishing amplifying from damping loops and fast from slow ones. Close with what carbon budgets mean for a temperature target, why methane cuts buy time but do not substitute for CO2 cuts, and the two uncertainties that dominate projections. Keep the tone analytical rather than advocacy-driven, and separate what is measured directly from what models project. Where you give a number, indicate its uncertainty range in words."#,
    // earthquakes and plate tectonics (asks ~1050 words out, 179 words in)
    r#"Write about 1,050 words explaining earthquakes from first principles to practical risk. Begin with plate motion - a few centimetres per year, driven by mantle convection and slab pull - and how stress accumulates on locked faults until it releases in seconds. Distinguish subduction, transform, and continental collision settings with one famous example of each, and explain magnitude scales properly: why a magnitude 7 releases about thirty times the energy of a magnitude 6, and why depth and distance often matter more than magnitude for damage. Cover aftershocks, liquefaction, and tsunami generation, then turn to forecasting: what earthquake early warning can do with a few seconds, why prediction of individual events remains out of reach, and how building codes and land-use decisions are where lives are actually saved. End with what a household in a seismic zone should concretely do. Assume the reader may travel to or live in a seismic region. Distinguish the shaking hazard from secondary hazards like fire following earthquake, and note why building age and soil type can matter more than distance from the epicentre."#,
    // antibiotic resistance and stewardship (asks ~1100 words out, 160 words in)
    r#"Antibiotics are a shared resource that depletes with use. Explain the problem and the responses in about 1,100 words. Start with the biology: how resistance genes arise and spread horizontally between bacteria, why a course of antibiotics selects for resistance in bystander microbes, and how resistance travels through hospitals, farms, and wastewater. Quantify the stakes with current mortality estimates and the shrinking pipeline of new drug classes, and explain the market failure - a new antibiotic is most valuable when it is used least. Then evaluate responses: stewardship programmes, diagnostics that distinguish viral from bacterial infection quickly, agricultural restrictions, vaccination, and new payment models such as subscription fees decoupled from volume. Finish with what an individual patient and a hospital pharmacist each control, and the one policy change with the largest expected effect. Avoid overstating apocalyptic framing: distinguish infections that are harder to treat from those that are untreatable, and note where resistance trends have actually reversed under good policy."#,
    // detecting exoplanets (asks ~1000 words out, 171 words in)
    r#"How do astronomers find planets around stars they cannot see directly? Write about 1,000 words covering the main detection methods and what each reveals. Explain the transit method with the arithmetic of a Jupiter and an Earth crossing a Sun-like star - depth of the dip, duration, and why the geometry makes most planets undetectable this way. Cover radial velocity wobble and its mass-inclination ambiguity, direct imaging and why it favours young giant planets far from their stars, gravitational microlensing, and astrometry. Discuss false positives, how follow-up observations confirm a candidate, and how combining transit radius with radial-velocity mass yields density and a first guess at composition. End with the search for potentially habitable worlds: what the habitable zone does and does not promise, and what a biosignature claim would need to be believed. Assume the reader knows what a light-year is and little more. Explain why finding an Earth twin around a Sun-like star is at the edge of current capability, while planets around small red dwarfs are comparatively easy."#,
    // sleep and circadian rhythms (asks ~1050 words out, 165 words in)
    r#"Write about 1,050 words on the science of sleep for someone who wants to fix theirs. Explain the two-process model - homeostatic sleep pressure building through the day and the circadian clock setting the window - and what happens across a night's cycles of light, deep, and REM sleep, including how the proportions shift toward morning. Cover light as the master time cue, why evening screens and morning sunlight matter quantitatively, caffeine's half-life and adenosine blocking, and alcohol's effect on sleep architecture despite helping people fall asleep. Address chronotypes, social jet lag, and shift work honestly, including what naps can and cannot repay. Finish with a two-week self-experiment protocol: what to change, what to measure, and how to tell whether it worked, plus the warning signs that mean seeing a doctor instead. Be careful with medical claims: distinguish correlation from causation in the sleep-and-health literature, and avoid recommending supplements whose evidence is weak. Assume the reader drinks coffee and will not give it up entirely."#,
    // rivers, deltas, and sediment (asks ~950 words out, 161 words in)
    r#"A river is a conveyor belt for sediment, and a delta is where the belt stops. Develop that idea over about 950 words. Trace sediment from mountain erosion through transport - dissolved load, suspended load, bedload - and how flow velocity decides what moves and what settles, shaping meanders, levees, and floodplains. Explain how deltas build lobes, switch channels, and subside under their own weight, with the Mississippi and the Mekong as contrasting cases. Then examine what dams do to this budget: sediment trapped upstream, starved deltas eroding, and coasts losing land that took millennia to accumulate, compounded by groundwater pumping and sea-level rise. Close with the management options - sediment diversions, dam removal, setback levees - and the hard trade-off between protecting today's cities and letting the river rebuild land. Give the sediment budget in plain terms a non-specialist can follow, and note how long delta building takes compared with a human lifetime, because that mismatch drives most policy failures."#,
    // suspension bridge engineering and failures (asks ~1200 words out, 206 words in)
    r#"Write about 1,200 words on how suspension bridges work and what their failures taught engineers. Start with the load path: deck to hangers to main cables to towers to anchorages, and why the cable's catenary shape makes the structure so efficient over long spans. Discuss materials across eras - iron wire, steel wire bundles spun in place, modern parallel-strand cables - and how corrosion inside a cable is inspected when the damage is hidden. Then the aerodynamics: why the original Tacoma Narrows bridge twisted itself apart in a moderate wind, what flutter is, and how deck shape, stiffening trusses, and wind-tunnel testing changed afterwards. Cover two more instructive cases, such as a cable or hanger failure and a construction-stage collapse, separating design error from maintenance neglect. Finish with how a modern long-span bridge is monitored - sensors, inspection intervals, load rating - and what residual risks remain even with good practice. Where numbers help, give them: typical span-to-sag ratios, cable safety factors, and wind speeds used in design checks. Assume the reader crosses a large bridge daily and wonders what could go wrong. Distinguish failures that give years of warning through inspection from those that can develop between inspections, and say which kind dominates modern risk."#,
    // the printing press and information revolutions (asks ~1100 words out, 189 words in)
    r#"The printing press is often called the internet of its age; test that analogy over about 1,100 words. First establish what actually changed after Gutenberg: the cost of a book, the number of titles in circulation by 1500, and why movable type suited alphabetic scripts while woodblock remained rational for Chinese characters. Trace consequences in three domains - religion and the Reformation's pamphlet wars, science and the standardization of diagrams and tables that let strangers replicate results, and state power through censorship, licensing, and eventually newspapers. Then press on the analogy: where print resembles social media (falling distribution costs, misinformation panics, new gatekeepers) and where it does not (speed, feedback, personalization). Include the often-missed preconditions - paper supply, literacy, urban markets, postal networks - that decided where print transformed society and where it sat unused. Conclude with what this history suggests about judging a new medium in its first chaotic decades. Resist both nostalgia and presentism: note what print made worse as well as better, including standardized propaganda and the freezing of errors into authoritative texts. Name your main historical sources or the kind of evidence behind your numbers."#,
    // Roman roads, aqueducts, and logistics (asks ~1050 words out, 175 words in)
    r#"Rome's empire ran on logistics more than legions. Write about 1,050 words explaining the engineering and organization behind its roads and aqueducts. For roads, cover the layered construction, surveying straight lines over terrain, milestones and relay stations, and realistic travel speeds for a courier, a marching legion, and an ox-cart of grain - and what those speeds implied for governing a province a month from the capital. For aqueducts, explain gradient discipline over tens of kilometres, siphons versus arcades, settling tanks, and how water was divided among public fountains, baths, and private users, including the fraud and illegal tapping that officials policed. Then examine maintenance as the real achievement: who paid, who inspected, and how the system decayed when funding and authority fragmented. End by comparing one modern infrastructure network that faces the same maintenance-over-construction problem, and what Rome's experience predicts for it. Assume the reader knows modern civil engineering only from driving on highways. Convert Roman units and costs into terms that convey scale, such as person-days of labour, rather than leaving them abstract."#,
    // solving the longitude problem (asks ~1100 words out, 198 words in)
    r#"For centuries sailors could measure latitude easily and longitude hardly at all, and ships wrecked on coasts they thought were far away. Tell the story and the science in about 1,100 words. Explain why longitude is a time problem - fifteen degrees per hour of Earth rotation - and the two rival solutions: astronomical methods using the Moon's motion or Jupiter's moons, and carrying accurate time from a reference port. Describe the obstacles for a sea clock: temperature, motion, humidity, and the need to hold seconds over a months-long voyage, and how John Harrison's successive designs attacked each one. Cover the institutional side too - prize competitions, trials, and the resistance of astronomers who judged the contest. Quantify the payoff: what an error of one degree meant at the equator, and how charts, chronometers, and later radio time signals and GPS each shrank the error. Finish with the general lesson about measurement problems that look like geography but are really about clocks. Give the human story its due without turning it into a lone-genius myth: instrument makers, mathematicians, and sailors' practical feedback all mattered. Note how long the solution took to become routine practice after it was demonstrated."#,
    // public libraries as civic infrastructure (asks ~950 words out, 180 words in)
    r#"Make the case, in about 950 words, for what a public library actually does for a town - and steelman the sceptic who says the internet replaced it. Inventory the functions beyond lending: internet access for people without it, a warm supervised space that asks nothing of you, children's early literacy, job-search and benefits help, local archives, and a venue where unlike neighbours share a room. Use evidence where it exists on returns per unit of funding, literacy outcomes, and usage patterns by income, and be honest about weak evidence and services that genuinely have moved online. Then design a library for a town of 30,000 with a flat budget: opening hours, staffing mix, collection versus programmes, digital lending economics and publisher restrictions, and partnerships with schools and clinics. End with the metrics you would report annually to prove value without reducing the library to a book warehouse. Assume the town council is deciding between library hours and road repairs, so frame value in terms a budget committee can weigh. Address rural access and transport, not only the building itself."#,
    // urban transit design and induced demand (asks ~1150 words out, 177 words in)
    r#"A city of 800,000 is choosing between widening its ring road, a bus rapid transit network, and a single metro line. Write about 1,150 words of analysis a transport planner would recognize. Start with induced demand: why added road capacity fills, the evidence from highway expansions, and the equivalent effect when transit improves. Compare the three options on capital cost per passenger-kilometre, construction disruption, network effects, and who benefits by income and neighbourhood. Explain the unglamorous determinants of transit success - frequency over speed, simple fares, safe walking routes to stops, land use around stations - and why a fast line through low-density sprawl underperforms a frequent bus in a dense corridor. Cover funding: fares, congestion charging, land-value capture, and the operating-subsidy argument. Recommend a phased plan with the first two years specified, and state what result would make you change your mind. Assume the city has cold winters and an ageing population, which changes what good transit means. Address safety and personal security on transit honestly, since perceived safety drives ridership as much as timetables do."#,
    // from coinage to central banks: how money works (asks ~1150 words out, 181 words in)
    r#"Explain how money works, in about 1,150 words, by following its history rather than starting from definitions. Begin with commodity money and coinage - why stamped metal solved trust problems, how debasement broke them, and what Gresham's law predicts. Move to paper claims on gold, fractional-reserve banking, and bank runs, showing with a small numerical example how a bank creates deposits by lending and why that is neither magic nor fraud. Then the central bank era: lender of last resort, fiat currency, inflation targeting, and how raising interest rates actually cools an economy through credit, asset prices, and exchange rates. Address the present: instant payments, stablecoins and central-bank digital currencies, and what problem each genuinely solves. Keep the thread on trust throughout - who must be trusted at each stage, and what happens when that trust fails, with one historical crisis as the worked example. Assume the reader has heard that money is 'backed by nothing' and is half-convinced. Take the strongest version of that worry seriously before answering it, and explain what tax obligations have to do with currency demand."#,
    // map projections and cartographic choices (asks ~1000 words out, 182 words in)
    r#"Every flat map of the Earth lies; the craft is choosing which lie to tell. Write about 1,000 words on map projections for a reader who has only met Mercator. Explain the four properties that cannot all survive flattening - area, shape, distance, direction - and use Tissot's indicatrix to visualize distortion. Compare Mercator, Gall-Peters, Robinson, and an azimuthal projection on what each preserves and what each mangles, including the famous Greenland-versus-Africa comparison and why Mercator remains the right choice for navigation and web maps despite it. Cover the practical layer: datums and why GPS coordinates can disagree with an old map by hundreds of metres, scale and generalization as you zoom out, and how choropleth choices - class breaks, normalization by population - can mislead honestly-drawn data. Finish with guidance for choosing a projection for three jobs: a classroom wall map, a flight-route display, and a disease-incidence map. Assume the reader will make maps for reports and presentations. Include a short decision table matching purpose to projection, and warn about the default settings in common software that silently choose for you."#,
    // economics of open-source infrastructure funding (asks ~1100 words out, 184 words in)
    r#"Critical open-source libraries are maintained by a handful of exhausted volunteers while billion-dollar companies depend on them. Analyse the funding problem in about 1,100 words. Start with the economics: software as a non-rival good, free-riding, and why the market underproduces maintenance even when total value is enormous. Survey the models that exist - corporate sponsorship, foundations, dual licensing, open-core, paid support, grants, and individual donations - with honest assessments of which projects each model fits and where each distorts incentives, for example toward features over security work. Discuss maintainer burnout as a supply constraint, governance succession when a founder leaves, and the security externality when an unmaintained dependency sits inside everything. Then design a funding mechanism for a mid-size infrastructure project with 200 corporate users: who pays, how much, what they get, and how you prevent capture by the largest sponsor. End with what governments buying software should require. Assume the reader maintains a small library themselves and is deciding whether to seek funding or walk away. Address the personal side - boundaries, saying no, and handing over - as seriously as the money."#,
    // evaluating a startup business model critically (asks ~1150 words out, 193 words in)
    r#"You are given a pitch: a subscription app for home cooks, 40,000 users, growing 8 percent monthly, burning cash. Write about 1,150 words teaching how to evaluate such a business critically, using this example throughout. Build the unit economics from scratch - acquisition cost by channel, conversion to paid, gross margin after payment fees and support, churn by cohort, and lifetime value - and show how small changes in churn flip the conclusion. Interrogate the moat: network effects, data, brand, switching costs, or none, and what a well-funded incumbent copying the feature set does to the plan. Examine distribution as the usual killer, capital efficiency, and the difference between growth that compounds and growth that is bought. List the questions you would ask the founders, the metrics you would demand by cohort rather than in aggregate, and the three failure modes you consider most likely. Conclude with the conditions under which you would invest anyway. Use round numbers and show your arithmetic so the reader can rerun it with different assumptions. Flag which figures in a real pitch deck are most often presented in a misleading way, and how you would spot it."#,
    // personal knowledge management that survives tools (asks ~1000 words out, 178 words in)
    r#"Design a personal knowledge system, in about 1,000 words, for a researcher who reads widely, writes occasionally, and has abandoned three note-taking apps already. Start from the failure modes: capture without retrieval, elaborate taxonomies nobody maintains, and notes that only make sense in the month they were written. Propose a workflow covering capture friction, a minimal organization scheme (folders, tags, links, or search-first - argue for one), and how reading notes become original writing through synthesis notes written in your own words. Integrate spaced repetition for facts worth retaining, and distinguish it from reference material better searched than memorized. Address tool lock-in directly: plain-text formats, export discipline, and what you lose leaving each class of tool. Finish with a weekly maintenance ritual under thirty minutes and a test - five questions the system should answer in under a minute - that tells the owner whether it is working. Assume the researcher writes essays and occasional reports, not academic papers. Include how to handle sources that disagree, so the system surfaces contradictions instead of hiding them in separate notes."#,
    // accessibility engineering for web applications (asks ~1050 words out, 175 words in)
    r#"Write about 1,050 words of practical accessibility engineering for a team shipping a complex web application with data tables, modals, and charts. Ground it in how people actually navigate: keyboard-only flow and visible focus, screen-reader announcement order, magnification, and voice control, rather than a checklist of rules. Cover semantic HTML as the foundation, when ARIA helps and when it actively harms, focus management in dialogs and route changes in single-page apps, and making charts and tables comprehensible without sight. Discuss colour contrast with real numbers, motion sensitivity, target sizes, and error messages that identify the field and the fix. Then the process side: automated checks in CI and their limits, manual test scripts, involving disabled users in research, and triaging accessibility bugs by task blockage rather than rule count. End with a prioritized first-month plan for an app that currently scores poorly. Assume the team has no accessibility specialist and one sprint per quarter for this work. Sequence your plan so the highest-blockage fixes land first, and say how you would prove progress to management."#,
    // supply chains and inventory under uncertainty (asks ~1100 words out, 168 words in)
    r#"A retailer stocks 5,000 products, demand is seasonal, and a supplier delay last year emptied shelves for a month. Write about 1,100 words on inventory and supply-chain decisions under uncertainty. Explain the core trade-off between holding cost and stockout cost, safety stock arithmetic with demand and lead-time variability, and why service level targets differ between a staple and a fashion item. Cover forecasting honestly - base rates, seasonality, promotions, and the bullwhip effect as orders amplify upstream - plus postponement, dual sourcing, and nearshoring as structural hedges with their price tags. Use a worked example: a product selling 100 units a week with a three-week lead time, and compute reorder point and safety stock for 95 and 99 percent service levels. Finish with what to monitor weekly, and how a small firm without leverage over suppliers can still buy resilience cheaply. Assume the retailer cannot afford enterprise forecasting software. Favour spreadsheet-level methods that a competent analyst can maintain, and identify the few products where sophisticated forecasting actually pays."#,
    // personal finance: index investing and risk (asks ~1050 words out, 183 words in)
    r#"Write about 1,050 words of clear, non-salesy guidance on long-term personal investing for a salaried beginner with an emergency fund and a twenty-year horizon. Explain what an index fund owns and why diversification works, using the arithmetic of fees compounding: the difference 1 percent a year makes over thirty years on a concrete sum. Cover risk properly - volatility versus permanent loss, sequence-of-returns risk near retirement, and why the right equity share depends on horizon and temperament rather than age alone. Discuss asset allocation across equities, bonds, and cash, rebalancing discipline, tax-advantaged accounts in general terms, and the behavioural traps: panic selling, performance chasing, and concentrated bets on an employer's stock. Address common objections - market timing, stock picking, property, crypto - fairly and with evidence standards stated. End with a simple default plan, the conditions that should change it, and a disclaimer that this is education, not personal advice. Assume the reader is paid monthly and can automate contributions. Address what to do with a windfall, and why the order - emergency fund, expensive debt, investing - matters more than fund selection."#,
    // negotiation: interests, alternatives, and tactics (asks ~1000 words out, 185 words in)
    r#"Teach negotiation in about 1,000 words through one running example: a freelancer renegotiating a contract with a client who pays late but provides steady work. Build the preparation first - interests beneath positions for both sides, each party's best alternative to agreement and how to strengthen yours before the conversation, and the zone of possible agreement with numbers attached. Then the conversation itself: anchoring and who should move first, trading concessions instead of giving them, using objective criteria like market rates, and handling the late-payment issue without poisoning the relationship. Cover the hard moments - a take-it-or-leave-it ultimatum, a negotiator who must check with a boss, silence, and a deadline that may be bluff. Distinguish distributive from integrative moves and show one package deal that makes both sides better off. Finish with how to document the agreement so it survives memory, and the mistakes that cost more than any tactic gains. Assume the freelancer values the relationship and does not want to win the negotiation and lose the client. Include exact phrasing for two or three key moments, since wording is where negotiations often turn."#,
    // product pricing strategy (asks ~1050 words out, 176 words in)
    r#"A small software company sells one product at a single price and suspects it is leaving money on the table while also losing price-sensitive users. Write about 1,050 words on pricing strategy. Start with value-based pricing: identifying the metric customers actually value - seats, usage, outcomes - and the fences that let different segments pay different amounts without resentment. Compare subscription, usage-based, and hybrid models on revenue predictability, customer budgeting, and the behaviour each incentivizes, including the perverse incentive when charging per seat discourages adoption. Cover price experimentation honestly: A/B tests, grandfathering, communicating an increase, and reading churn signals without overreacting to noise. Use a worked example with three tiers and plausible conversion numbers to show revenue and margin effects. End with the psychology that is legitimate - anchoring with a decoy tier, annual discounts - versus dark patterns, and a ninety-day plan to test a new structure. Assume the company has two thousand paying customers and limited ability to run large experiments. Explain how to learn from small samples and customer interviews without fooling yourself."#,
    // teaching fractions to ten-year-olds (asks ~950 words out, 195 words in)
    r#"Design a lesson sequence, in about 950 words, that teaches fractions to ten-year-olds who currently think one quarter is bigger than one third because four is bigger than three. Start by diagnosing that misconception and others like it, then build the concept in order: fractions as equal parts of a whole with physical materials, fractions as numbers on a number line, equivalence through folding and shading, and comparison strategies that do not collapse into a memorized rule. Specify activities, the exact questions a teacher asks at each step, and how to respond to the three wrong answers you most expect. Include a short formative assessment - five questions that reveal understanding rather than procedure - and what to reteach based on each pattern of answers. Address mixed ability without boring the fastest or losing the slowest, and finish with how this groundwork pays off when addition of fractions arrives, and the one shortcut you would refuse to teach early. Assume a class of thirty with one teacher and no classroom assistant. Keep materials cheap and reusable, and include how you would handle a child who finishes instantly and one who is still counting on fingers."#,
    // a short story about a lighthouse keeper, with craft notes (asks ~1150 words out, 194 words in)
    r#"Write a short story of roughly 900 words about a lighthouse keeper on the last night before the light is automated, then add about 250 words of craft notes after it. The keeper has tended the light for thirty years; a storm is rising; a small boat that should not be out there is signalling. Let the story turn on a decision only this keeper, with this history, would make - avoid a twist ending and avoid nostalgia doing all the work. Ground the scene in the physical reality of the job: lamp mechanics, logbook entries, weather instruments, the routine checks performed by hand. Use present-tense passages sparingly if at all, keep dialogue minimal and earned, and let one recurring image change meaning between the opening and the close. In the craft notes, explain your choices of point of view, structure, and that recurring image, and name one passage you cut and why. Mark the boundary between story and notes clearly. Let the keeper be competent and unsentimental; the emotion should come from action and detail rather than declared feelings. The boat's crew should remain mostly unseen, so the decision stays the keeper's alone."#,
    // planning a two-week trip on a tight budget (asks ~1000 words out, 198 words in)
    r#"Plan a two-week trip, in about 1,000 words, for two travellers with a total budget equivalent to 1,800 US dollars excluding international flights, visiting one country of your choice in depth rather than five superficially. Justify the country choice against the budget, then build the itinerary day by day with a mix of one major city, smaller towns, and countryside, realistic travel times between stops, and rest days that prevent the trip becoming an endurance event. Break the budget down by lodging, food, local transport, activities, and contingency, showing where money is saved without misery - markets and cooking some meals, overnight trains, free museum days - and the two experiences worth splurging on. Cover logistics people forget: visas, cash versus card, SIM or eSIM, travel insurance, packing for the season, and a plan B for a cancelled train or a sick day. End with a short list of etiquette and a few phrases in the local language that matter most. Assume the travellers are fit, curious, and more interested in food and landscape than nightlife. Include a realistic daily rhythm with downtime, and note which bookings must be made in advance and which are better left flexible."#,
    // fermentation at home: bread, yoghurt, pickles (asks ~1000 words out, 179 words in)
    r#"Write a practical guide of about 1,000 words to home fermentation covering three projects: a sourdough starter and loaf, yoghurt, and lacto-fermented pickles. Explain the shared microbiology once - which organisms do the work, what acid does to safety and flavour, and the roles of temperature, salt concentration, and time, with numbers for each project. Give stepwise methods with timings a working person can fit around a job, the visual and smell cues that replace guesswork, and troubleshooting for the common failures: a starter that will not rise, yoghurt that sets thin or grainy, pickles that go soft or grow mould, distinguishing harmless kahm yeast from contamination that means throwing food away. Cover equipment honestly - what is essential, what is marketing - and food-safety boundaries, including when fermentation is not a substitute for refrigeration or canning. Finish with a four-week schedule that builds skill in order. Assume a small kitchen with a fridge, an oven, and no special equipment budget. Include storage and shelf-life guidance for each finished product, and what to do with surplus starter and whey."#,
    // learning a language as an adult (asks ~1050 words out, 187 words in)
    r#"Design a language-learning programme of about 1,050 words for an adult with forty-five minutes a day who wants conversational ability in a language unrelated to their own within a year. Set honest expectations first: what proficiency levels mean in practice, how vocabulary size maps to comprehension, and why adults progress differently from children rather than simply worse. Build the daily routine from the evidence - spaced repetition for high-frequency vocabulary, comprehensible input at the right difficulty, early speaking with feedback, and pronunciation work before bad habits fossilize - allocating the forty-five minutes concretely. Address grammar: how much explicit study, in what order, and how to notice patterns in input instead of memorizing tables. Cover plateaus, motivation design, finding conversation partners cheaply, and measuring progress monthly with a test that cannot be gamed. End with a week-by-week outline of the first month and the decision points where the plan should change. Assume the learner has no access to classes and is studying alone with a phone. Be specific about free or cheap resources by type rather than brand, and how to judge whether a resource is any good."#,
    // debate: AI tools in schools, both sides (asks ~1100 words out, 178 words in)
    r#"Stage a structured debate of about 1,100 words on whether schools should permit students to use AI assistants for homework. Present the strongest case for permission first: personal tutoring at scale, feedback speed, preparing students for a workplace that uses these tools, and equity for students whose parents cannot help. Then the strongest case against: homework exists to build unaided capability, assessment validity, over-reliance during skill formation, and the evidence on effort and retention. Give each side its best evidence and its reply to the other side's best point, avoiding straw men. Then step back as adjudicator: distinguish uses by age and subject, propose a policy a real school could enforce - disclosure rules, in-class unaided assessment, taught prompting and verification skills - and state what evidence, if it appeared in five years, would settle the argument. Keep the tone analytical rather than polemical throughout. Assume the school serves a mixed-income community where some students have private tutoring and others have no quiet place to work. That inequality should figure in both sides' arguments, not as an afterthought."#,
    // designing a board game: rules and balance (asks ~1000 words out, 179 words in)
    r#"Design an original board game for three to five players that plays in under an hour, and present it in about 1,000 words as a rulebook excerpt plus design notes. Theme it around restoring a flooded coastal city: players rebuild districts, manage a shared water level, and compete for influence. Specify components, setup, turn structure, the core decision each turn, how the water threat escalates, and how the game ends with a winner even if the city falls. Then, in the design notes, analyse balance: how you prevent a runaway leader, why the last player is not disadvantaged, how randomness is dosed so skill matters, and what happens with three players versus five. Describe two playtest failures you would expect, the symptom that reveals each, and the adjustment you would try. Make the rules precise enough that a group could play without asking you questions - define every term you use. Assume components must be cheap to manufacture: cards, tokens, and one board. Note how the theme and mechanics reinforce each other rather than the theme being pasted on."#,
    // why the sky is blue: optics from first principles (asks ~950 words out, 191 words in)
    r#"Explain why the sky is blue, in about 950 words, from first principles and without hand-waving. Start with sunlight's spectrum and what air molecules do to light: Rayleigh scattering, why shorter wavelengths scatter far more strongly - the fourth-power dependence - and why that gives blue rather than violet, given both the solar spectrum and human vision. Explain why the sky is not uniformly saturated: whitening near the horizon from multiple scattering and aerosols, and why looking away from the Sun differs from looking toward it. Then sunsets: the long path through the atmosphere stripping blue first, and why volcanic aerosols and smoke produce exceptional reds. Cover polarization of skylight and how insects and navigators use it, why the sky darkens with altitude until it is black in daytime at the edge of space, and what colour the sky would be under a redder star. Include one kitchen-table experiment with a glass of water and a torch that demonstrates the effect. Assume the reader remembers school physics but not the mathematics. Use ratios and comparisons instead of formulae where possible, and correct the common claim that the sky reflects the ocean."#,
];

/// Short topic phrase per initial prompt, same index. Substituted
/// into follow-up templates so a follow-up names its subject.
pub const PROMPT_TOPICS: [&str; 48] = [
    "state-channel settlement for decentralized inference",
    "verifiable compute and inference metering",
    "mesh routing and NAT traversal for inference traffic",
    "database index design for time-series workloads",
    "incident response for cascading failures",
    "compiler optimization passes for a small language",
    "threat modeling a self-hosted home server",
    "designing a rate limiter for a public API",
    "migrating a monolith to modular services",
    "BFT consensus and finality gadgets",
    "LLM inference serving: batching and KV cache",
    "designing an async runtime in Rust",
    "backup and restore strategy that survives ransomware",
    "SLOs, error budgets, and observability",
    "how vaccines train the immune system",
    "ocean tides and coastal flooding",
    "soil health and regenerative agriculture",
    "how GPS positioning actually works",
    "the carbon cycle and climate feedbacks",
    "earthquakes and plate tectonics",
    "antibiotic resistance and stewardship",
    "detecting exoplanets",
    "sleep and circadian rhythms",
    "rivers, deltas, and sediment",
    "suspension bridge engineering and failures",
    "the printing press and information revolutions",
    "Roman roads, aqueducts, and logistics",
    "solving the longitude problem",
    "public libraries as civic infrastructure",
    "urban transit design and induced demand",
    "from coinage to central banks: how money works",
    "map projections and cartographic choices",
    "economics of open-source infrastructure funding",
    "evaluating a startup business model critically",
    "personal knowledge management that survives tools",
    "accessibility engineering for web applications",
    "supply chains and inventory under uncertainty",
    "personal finance: index investing and risk",
    "negotiation: interests, alternatives, and tactics",
    "product pricing strategy",
    "teaching fractions to ten-year-olds",
    "a short story about a lighthouse keeper, with craft notes",
    "planning a two-week trip on a tight budget",
    "fermentation at home: bread, yoghurt, pickles",
    "learning a language as an adult",
    "debate: AI tools in schools, both sides",
    "designing a board game: rules and balance",
    "why the sky is blue: optics from first principles",
];

/// Requested output length (words) per initial prompt, same index.
pub const PROMPT_OUTPUT_WORDS: [u16; 48] = [
    1200, 1150, 1100, 1200, 1050, 1150, 1100, 1000, 1200, 1150, 1200, 1100, 1050, 1000, 1100, 1050, 1100, 1000, 1150, 1050, 1100, 1000, 1050, 950, 1200, 1100, 1050, 1100, 950, 1150, 1150, 1000, 1100, 1150, 1000, 1050, 1100, 1050, 1000, 1050, 950, 1150, 1000, 1000, 1050, 1100, 1000, 950,
];

/// Follow-up turn templates, grouped by kind (4 variants each):
/// critique, expand, examples, edge, synthesis, applied.
/// `{topic}` is replaced with PROMPT_TOPICS[initial_idx].
/// Each builds on the previous answer in the same session and
/// forbids restating it, so every turn is new work.
pub const FOLLOWUP_POOL: [&str; 24] = [
    // critique (asks ~1000 words out, 156 words in)
    r#"Now turn critic on your previous answer about {topic}. Write about 1,000 words identifying its three weakest claims - the places where you asserted more than the evidence supports, used a number without checking its sensitivity, or quietly assumed the favourable case. For each weak claim, state it fairly in one sentence, present the strongest counterargument or counterexample you can construct, and then either repair the claim with a narrower, defensible version or concede it and say what changes downstream if it falls. Do not repeat the original answer's structure or re-explain background the reader now has. End by restating, in a short paragraph, the version of your position that survives your own criticism, and name the single piece of evidence that would most change your mind. Where you use a number, show whether the conclusion survives halving or doubling it. Rank your three criticisms by damage done, and spend the most words on the worst."#,
    // critique (asks ~950 words out, 145 words in)
    r#"Take the opposing side. In about 950 words, argue against the main recommendation or conclusion of your previous answer on {topic}, as a well-informed sceptic would - not a straw man. Steelman the alternative: what does it explain better, which costs or risks did your first answer underweight, and whose interests does your original recommendation quietly favour? Use at least two concrete cases or numbers that cut against your first answer, and address the strongest point in its favour head-on rather than ignoring it. Close with an adjudication: where the sceptic wins, where your original answer still stands, and what a decision-maker should do differently having heard both sides. Do not simply summarise the first answer again. Write it as the sceptic would publish it, with a title. Concede nothing cheaply; the adjudication at the end is where balance belongs, not sprinkled through the argument."#,
    // critique (asks ~1050 words out, 149 words in)
    r#"Audit the assumptions underneath your previous answer about {topic}. Write about 1,050 words listing the load-bearing assumptions you made - about scale, costs, human behaviour, technology, institutions, or timescales - including at least two you did not state explicitly. For each assumption, estimate how wrong it could plausibly be, and trace what happens to your conclusions at the pessimistic and optimistic ends of that range: which recommendations survive, which invert, and which become irrelevant. Where an assumption can be tested cheaply, describe the test and what result would trigger a change of plan. Finish with a revised, shorter set of recommendations that are robust across the widest range of assumptions, clearly separated from the ones that only work if everything goes well. Present the assumptions as a table with columns for the assumption, plausible range, and consequence if wrong. Keep the prose for the two assumptions that matter most."#,
    // critique (asks ~900 words out, 150 words in)
    r#"Your previous answer on {topic} was written for a general reader. Now write about 900 words as a specialist reviewer for a journal or professional body in the field. Identify where the answer oversimplified, where terminology was used loosely, where the consensus is actually contested among experts, and where a practitioner would object that the advice ignores operational reality. Correct the record where correction is needed, citing the kind of evidence or named debate involved rather than inventing precise citations. Also note what the answer got importantly right that popular treatments usually miss. End with the three questions a specialist would ask next, and why each is hard. Assume the reader has your previous answer in front of them; do not repeat it. Be collegial but exact, the way a good reviewer is. Distinguish errors of fact from matters of emphasis, and say which corrections would change a reader's decisions."#,
    // expand (asks ~1100 words out, 164 words in)
    r#"Go deeper on the single most important mechanism in your previous answer about {topic} - the part everything else depends on. Write about 1,100 words at mechanism level: the step-by-step causal chain, the quantities involved and their typical magnitudes, where the process saturates or breaks down, and how it behaves at ten times and one-tenth the scale you originally discussed. Include one worked numerical example carried through from inputs to result, showing your arithmetic so a reader can change the inputs. Address the most common misconception about this mechanism and why it persists. Do not re-cover the rest of the previous answer; this turn is a zoom lens on one part of it, and it should leave the reader able to predict behaviour in a case neither answer has mentioned. Include a diagram described in words - boxes, arrows, and what flows along them - precise enough that a reader could draw it. Note where feedback loops make the chain circular rather than linear."#,
    // expand (asks ~1050 words out, 156 words in)
    r#"Extend your previous answer on {topic} backwards and forwards in time, in about 1,050 words. First, the history: how did the current situation arise, which earlier solutions were tried and abandoned, and what constraints from the past still shape the options today - name the turning points rather than giving a chronicle. Then the next decade: which trends you identified will strengthen, which will reverse, and what new factor could make the whole framing obsolete. For each future claim, give a rough probability and the early indicator that would confirm or refute it within two years. Connect the two halves explicitly: at least one lesson from the history should change how much confidence you place in a forecast. Avoid repeating the original answer's recommendations except where the timeline changes them. Date your turning points and forecasts. Avoid hindsight bias: at each historical moment, note what a reasonable observer then believed, not only what we know now."#,
    // expand (asks ~1000 words out, 154 words in)
    r#"Your previous answer on {topic} treated the subject at one level of scale. Now write about 1,000 words moving one level down and one level up. Down: the components, actors, or processes inside the system you described, how they interact, and where their individual incentives or physics produce behaviour the whole-system view hides. Up: the larger system this sits inside - the market, institution, ecosystem, or physical environment - and how constraints from that level limit what any local solution can achieve. Use one concrete example at each level. Finish by identifying the level at which intervention is most effective and defending that choice against the obvious alternative. Do not restate the original answer; assume it is known and build the storeys above and below it. Use a consistent example carried across all three levels so the reader can track the same entity up and down the scales. Name the interactions between levels explicitly."#,
    // expand (asks ~1150 words out, 156 words in)
    r#"Build the quantitative model that your previous answer on {topic} only gestured at. In about 1,150 words, define the key variables, state the relationships between them as explicit formulas or proportionalities, and plug in realistic values with sources of uncertainty flagged. Run the model on three scenarios - pessimistic, central, optimistic - and present the results in a small table. Then do sensitivity analysis in words: which single input, if wrong by a factor of two, changes the conclusion most, and which inputs barely matter despite being argued about. State clearly where the model is too crude to trust, what data would improve it, and whether the model's verdict strengthens or undermines your original recommendation. Show enough arithmetic that a reader with a spreadsheet could reproduce it. State your units and keep them consistent. If you annualize or convert currencies or scales, show the conversion once. Round results to the precision the inputs deserve, no more."#,
    // examples (asks ~1000 words out, 160 words in)
    r#"Ground your previous answer about {topic} in concrete cases. Write about 1,000 words presenting three worked examples at different scales - small, typical, and extreme - each carried through with real numbers, decisions, and outcomes, whether historical, contemporary, or carefully constructed hypotheticals labelled as such. For each example, show where the principles from your first answer held, where they bent, and what the case teaches that the abstract treatment missed. Make the three cases differ in a way that matters - different constraints, different actors, different failure modes - rather than the same story three times. End with a short synthesis: the pattern across cases, and the boundary beyond which the examples stop being a reliable guide. Do not re-explain the theory except as needed to read the cases. Give each case a heading naming its scale and setting. Prefer real cases where you are confident of the facts; where you are not, construct the case and label it hypothetical."#,
    // examples (asks ~950 words out, 158 words in)
    r#"Write about 950 words as a narrative case study that puts your previous answer on {topic} into practice. Invent or recount one specific situation with named actors, a place, a budget or constraint set, and a timeline; walk through the decisions as they arose, including one decision that went wrong and had to be revisited. Show the trade-offs from inside the situation, where information was incomplete and options were worse than the textbook suggests. Quantify costs and results where the subject allows. Then step back: which parts of your original answer proved most useful under pressure, which proved naive, and what you would add to it now. Keep the story tight and purposeful - every scene should test an idea from the first answer rather than decorate it. Write in past tense with dates or elapsed times, so cause and effect are visible. Resist making the protagonist unusually wise; they should make the mistakes a real person would."#,
    // examples (asks ~1050 words out, 145 words in)
    r#"Compare how {topic} plays out in three different contexts - for example three countries, three industries, three eras, or three sizes of organization, choosing the contrast that is most instructive. In about 1,050 words, describe each context's approach, constraints, and results, then analyse why the same underlying principles produced different outcomes: which differences were due to context, which to choices, and which to luck. Include at least one context where the approach your first answer recommended was tried and failed, and diagnose why. Finish with transfer guidance: what a reader in a fourth context should copy, what they should adapt, and what they should avoid importing. Assume the principles from your previous answer are known; this turn is about variation, not restatement. Open with a compact comparison table, then spend the prose on explanation. The table should compare constraints and outcomes, not just list features."#,
    // examples (asks ~900 words out, 148 words in)
    r#"Turn your previous answer on {topic} into teaching material. Write about 900 words containing: a two-paragraph explanation suitable for a bright fourteen-year-old, using one everyday analogy and flagging where it breaks; a worked example with numbers that a learner can follow line by line; three practice questions of increasing difficulty with model answers kept separate at the end; and the two misconceptions learners most commonly form, with a correction for each that addresses why the wrong idea feels right. Keep the level honest - simplify language, not the underlying logic, and note explicitly anything you simplified. Do not repeat the original answer's full argument; select only what a learner needs first, and say what you deliberately left for later. Keep sentences short and concrete in the learner-facing parts. The model answers should show reasoning, not only results, and the practice questions must be answerable from the explanation given."#,
    // edge (asks ~1000 words out, 174 words in)
    r#"Stress-test your previous answer on {topic} at its edges. Write about 1,000 words exploring boundary conditions and failure modes: the smallest and largest scales at which your recommendations still work, the adversarial actor who games the system you described, the correlated failure where several safeguards collapse together, and the slow degradation nobody notices until it is expensive. For each failure mode, describe how it would first become visible - the early warning sign - and whether the design fails gracefully or catastrophically. Include at least one edge case where following your original advice literally would cause harm, and revise the advice to guard against it. End with a short list of conditions under which the reader should abandon the approach entirely and choose something else. Do not repeat the main argument; this is the map of where it stops working. Order the failure modes by a combination of likelihood and severity, and say which one you would spend money preventing first. Distinguish failures of the design from failures of the environment it sits in."#,
    // edge (asks ~1050 words out, 155 words in)
    r#"Consider what happens when the people inside your previous answer about {topic} behave strategically. In about 1,050 words, analyse incentives and gaming: who profits from the arrangement you described, who bears its costs, what each actor will do to shift costs onto others, and how metrics you proposed will be gamed once they become targets. Cover free-riding, moral hazard, and the tragedy-of-the-commons version of the problem where relevant, with one concrete scenario of the system being exploited exactly as designed. Then propose safeguards - audits, caps, transparency, aligned payments, exit options - and assess what each safeguard costs and what new gaming it invites. Finish by judging whether the system is stable under strategic behaviour or only works while participants are well-intentioned, and what that implies for adoption. Model at least one interaction as a small game with payoffs, described in words or a tiny table. Show the equilibrium, not only the temptation to defect."#,
    // edge (asks ~950 words out, 157 words in)
    r#"Write about 950 words on the exceptions to your previous answer about {topic}: the cases where the general rule reverses, the populations or settings it does not fit, and the historical episodes that contradict its tidy story. Take each exception seriously rather than explaining it away - state what the rule predicts, what actually happens, and what modification to the rule the exception forces. Distinguish exceptions that merely add a footnote from the one that, if common, would overturn the main conclusion, and estimate how common each actually is. Where experts disagree about whether something is an exception or a refutation, present both readings. End with a restated, narrower version of your original claim that honestly marks its own boundaries. Assume the original answer is in front of the reader. Quantify frequency wherever you can, even roughly - one case in ten, one in a thousand - because an exception's importance depends entirely on its base rate."#,
    // edge (asks ~1100 words out, 165 words in)
    r#"Run a pre-mortem on the plan or recommendation in your previous answer about {topic}. Imagine it is two years later and the effort has clearly failed; write about 1,100 words reconstructing the most plausible story of that failure. Work backwards through causes in layers: the immediate trigger, the decisions that made the system fragile, the warning signs that were visible and rationalized away, and the incentives that made smart people ignore them. Include one cause that is nobody's fault - bad luck or a changed environment - and show how a robust plan would have absorbed it. Then convert the story into prevention: the three earliest, cheapest interventions that would have changed the outcome, and the monitoring that would have caught the drift in time. Be specific to this subject; generic project-management advice does not count. Write the failure story first, in narrative form, before turning to prevention. Include the moment when success still looked likely, and what metric was misleading everyone at that point."#,
    // synthesis (asks ~1050 words out, 167 words in)
    r#"Connect your previous answer on {topic} to one adjacent field where the same pattern appears, and write about 1,050 words on what the comparison reveals. Choose the adjacency for insight, not novelty - a shared mechanism, a shared dilemma, or a solution in one field that the other has not tried. Map the correspondence carefully: what plays the role of what, where the analogy holds, and where it breaks in ways that matter. Import at least one idea from the adjacent field that would genuinely improve practice in this one, and export one lesson in the other direction. End with the deeper principle both fields illustrate, stated in a form a reader could apply to a third field neither of us has mentioned. Do not re-summarise the original answer beyond what the comparison needs. Choose the adjacent field from a different broad domain than the original - if the topic is technical, borrow from biology, history, or economics, and vice versa. Justify the choice in one sentence."#,
    // synthesis (asks ~1000 words out, 153 words in)
    r#"Distil your previous answer on {topic} into a decision framework someone can actually use, in about 1,000 words. Identify the four to six variables that determine the right choice, the questions that measure each one, and the thresholds where the recommendation flips. Present it as a sequence of decisions or a scoring rubric, then run two contrasting scenarios through the framework to show it producing different, defensible answers. Address the framework's own limits: which important factors it omits, where judgement must override the rubric, and how a user would notice the framework itself is outdated. Finish with a one-paragraph version a busy decision-maker could keep, and note what is lost in that compression. The framework must be sharper than the original answer, not a summary of it. Make the framework usable by someone who has not read the original answer: define each variable operationally, with the question or measurement that fills it in."#,
    // synthesis (asks ~1100 words out, 177 words in)
    r#"Write about 1,100 words integrating your previous answer on {topic} with the wider debate around it. Map the main schools of thought or stakeholder positions - who holds each, what evidence they cite, what values underneath the evidence they will not compromise - and locate your original answer on that map honestly, including which camp it quietly belongs to. Identify the points of genuine agreement across camps, the empirical questions that could in principle be settled, and the value conflicts that no evidence will settle. Then attempt a synthesis: the position that takes the strongest point from each side, what it concedes, and what new problem it creates. End with what you would say to a newcomer who wants to know what is actually known, what is contested, and what is merely fashionable. Avoid repeating your first answer's argument; this turn is about the landscape, not the plot. Attribute positions to types of actor or school rather than inventing named individuals. Where a position is held mainly because of material interest, say so plainly and without cynicism."#,
    // synthesis (asks ~950 words out, 156 words in)
    r#"Extract the transferable principles from your previous answer on {topic}. In about 950 words, state five principles that apply beyond this subject - each in one bold sentence, followed by how it manifested here, one example from a completely different domain, and the conditions under which the principle misleads. Order them from most to least general. Then show the principles in conflict: at least one pair that pulls in opposite directions in a real decision, and how to weigh them. Finish with a short personal checklist a reader could apply to an unrelated problem this week. The principles must be earned from the preceding analysis, not generic wisdom pasted on top; if a principle would fit any topic equally well, sharpen it until it would not. Each principle should be falsifiable in the sense that you can describe a situation where following it would be wrong. If you cannot, the principle is a slogan; rewrite it."#,
    // applied (asks ~1050 words out, 157 words in)
    r#"Convert your previous answer on {topic} into an implementation plan for a specific, plausible adopter - choose one and describe them briefly. Write about 1,050 words covering: the first two weeks in day-level detail, the first quarter's milestones, required resources and rough costs, who must agree and how to persuade the sceptical one, and the metrics reviewed at each stage with the thresholds that trigger continuing, adjusting, or stopping. Include the most likely point of failure in implementation - not in theory - and the contingency for it. Sequence matters: explain why each step precedes the next and what breaks if they are reordered. End with a checklist the adopter could print. Assume the reasoning from your first answer is accepted; this turn is purely about execution. Put dates or elapsed weeks on milestones, and name an owner for each step by role. Include what the adopter should explicitly stop doing to make room for the plan."#,
    // applied (asks ~950 words out, 160 words in)
    r#"Write about 950 words in the form of a briefing memo to a decision-maker who has five minutes, building on your previous answer about {topic}. Structure it as: the decision required and the deadline; the recommendation in two sentences; the evidence in three bullets with numbers; the costs and risks in three bullets, honestly stated; the alternative considered and why it lost; and what happens if the decision is deferred. Then, after the memo, add a short annex anticipating the five hardest questions the decision-maker will ask, with a two-to-three-sentence answer to each that does not bluff. Keep the memo itself free of jargon and hedging, but let the annex show where uncertainty genuinely lies. Do not repeat the full original analysis; compress it the way a good chief of staff would. Write the memo so it survives being forwarded without context. Numbers in the memo must match the original answer's numbers; if you revise an estimate, flag the revision."#,
    // applied (asks ~1000 words out, 165 words in)
    r#"Design an experiment or pilot that would test the central claim of your previous answer on {topic}, in about 1,000 words. Specify the hypothesis in falsifiable form, the intervention and comparison conditions, what you would measure and how, sample size or duration reasoning in plain terms, and the confounders most likely to fool you with the controls for each. Address ethics and practicality where people are involved, and cost in rough terms. Pre-commit to interpretation: what result would confirm the claim, what would refute it, and what would be inconclusive - and what you would do in each case. If a true experiment is impossible, design the best observational alternative and state its weaknesses plainly. Finish with the smallest version of the test that would still be informative, runnable within a month. Include a stopping rule and a plan for publishing or sharing the result either way, so the pilot cannot quietly disappear if it disappoints. State who should not run this test and why."#,
    // applied (asks ~900 words out, 164 words in)
    r#"Write a frequently-asked-questions document of about 900 words that a practitioner could hand to newcomers, based on your previous answer about {topic}. Choose the eight questions beginners actually ask - including the naive one experts are tired of and the sharp one that exposes a real weakness - and answer each in a tight paragraph that is useful without requiring the original answer. Where the honest answer is 'it depends', say what it depends on and give the default. Include one question about cost, one about how long things take, and one about what goes wrong most often. Order the questions as a newcomer's curiosity would, not by the original answer's structure. End with pointers to the two or three things to read or try next, described by type rather than invented titles. Write answers a newcomer can act on the same day. Avoid 'see the documentation' style deflections; if a question has no short answer, say so and give the first step instead."#,
];

/// Kind per follow-up template, same index as FOLLOWUP_POOL.
pub const FOLLOWUP_KINDS: [&str; 24] = [
    "critique", "critique", "critique", "critique", "expand", "expand", "expand", "expand", "examples", "examples", "examples", "examples", "edge", "edge", "edge", "edge", "synthesis", "synthesis", "synthesis", "synthesis", "applied", "applied", "applied", "applied",
];

/// Requested output length (words) per follow-up, same index.
pub const FOLLOWUP_OUTPUT_WORDS: [u16; 24] = [
    1000, 950, 1050, 900, 1100, 1050, 1000, 1150, 1000, 950, 1050, 900, 1000, 1050, 950, 1100, 1050, 1000, 1100, 950, 1050, 950, 1000, 900,
];

/// Initial prompt index for one session.
///
/// `attempt_seq` is attempts already counted today PLUS the
/// parallel slot (0, 1, 2), so parallel sessions of one agent
/// never share a prompt. Coefficients 13/5/7 are all coprime to
/// 48, which guarantees: 24 attempts in a day are all distinct,
/// agents with different numbers differ at the same attempt
/// count, and the whole pattern rotates daily on a 48-day cycle
/// instead of repeating the same sequence every day (the old
/// `(attempts + agent*7) % 18` reset daily and cycled in 18).
pub fn initial_prompt_idx(epoch_day: u64, attempt_seq: usize, agent_num: usize) -> usize {
    ((epoch_day % 48) as usize * 13 + attempt_seq * 5 + agent_num * 7) % PROMPT_POOL.len()
}

/// Advance from `start` by a coprime step until the index is not
/// in `in_use` (prompt indices of sessions currently in flight
/// fleet-wide). Optional, but this is what turns "usually
/// distinct across agents" into a guarantee when agents are at
/// different attempt counts. Bounded: returns `start` only if
/// every index is in use.
pub fn next_free_prompt_idx(start: usize, in_use: &[usize]) -> usize {
    let mut idx = start % PROMPT_POOL.len();
    for _ in 0..PROMPT_POOL.len() {
        if !in_use.contains(&idx) {
            return idx;
        }
        idx = (idx + 5) % PROMPT_POOL.len();
    }
    start % PROMPT_POOL.len()
}

/// Follow-up template index for turn `turn` (1 = first follow-up
/// after the initial answer). Kind rotates through all six kinds
/// over six turns, starting at a kind determined by the initial
/// prompt, so different sessions have different conversation
/// arcs; the variant within the kind varies by agent and attempt,
/// so parallel/fleet sessions do not send identical follow-ups.
/// Templates repeat only after 12 turns.
pub fn followup_idx(initial_idx: usize, turn: usize, agent_num: usize, attempt_seq: usize) -> usize {
    let kind = (initial_idx + turn.saturating_sub(1)) % 6;
    let variant = (agent_num + attempt_seq + turn) % 4;
    kind * 4 + variant
}

/// Render a follow-up template for a session's topic.
pub fn render_followup(followup_idx: usize, initial_idx: usize) -> String {
    FOLLOWUP_POOL[followup_idx % FOLLOWUP_POOL.len()]
        .replace("{topic}", PROMPT_TOPICS[initial_idx % PROMPT_TOPICS.len()])
}

/// Prompt-token estimate, identical convention to the existing
/// escrow sizing (`chars / 4`). For a multi-turn session the
/// integrator should sum this over all turns actually sent if
/// sizing escrow for the whole session, not just turn one.
pub fn prompt_tokens_estimate(text: &str) -> f64 {
    text.len() as f64 / 4.0
}


/// Render a follow-up for a STATELESS turn (no retained history):
/// topic template + truncated prior-reply excerpt (first ~250
/// words + last ~100 words) so the follow-up still has context.
/// The live multi-turn bridge is stateful (full message history
/// each turn) and uses render_followup; this is the documented
/// fallback if a miner/path ever proves stateless.
pub fn render_followup_with_excerpt(followup_idx: usize, initial_idx: usize, prior_reply: &str) -> String {
    let base = render_followup(followup_idx, initial_idx);
    let words: Vec<&str> = prior_reply.split_whitespace().collect();
    if words.is_empty() {
        return base;
    }
    let excerpt = if words.len() <= 350 {
        words.join(" ")
    } else {
        format!("{} … {}", words[..250].join(" "), words[words.len() - 100..].join(" "))
    };
    format!("{base}\n\nContext from the previous answer (excerpt):\n{excerpt}")
}

/// All prompts for one session: initial + (turns-1) rendered
/// follow-ups. turns is clamped to 1..=30 (regime-B long ladder 17/24/30) by the caller/guard (deadline/latency/tariff-stopped in bridge);
/// here 0 behaves as 1.
pub fn session_prompts(initial_idx: usize, turns: usize, agent_num: usize, attempt_seq: usize) -> Vec<String> {
    let turns = turns.clamp(1, 128);
    let mut out = vec![PROMPT_POOL[initial_idx % PROMPT_POOL.len()].to_string()];
    // Regime-B long (17-30 turns): templates repeat after 12, so
    // turns 13+ carry a distinct research angle each — follow-ups
    // stay unique, build on the retained history, never verbatim.
    const LONG_ANGLES: [&str; 18] = [
        "Now isolate the single assumption your whole argument most depends on, state what evidence would falsify it, and re-derive your main conclusion without it.",
        "Next, quantify the second-order effects: who gains, who loses, and what behaviour changes once everyone adapts to your recommendation.",
        "Now stress-test against an adversary who has read your previous answers and optimises specifically to break the mechanism you proposed.",
        "Next, compare your approach with the strongest historical analogue you have not yet used, and explain where the analogy misleads.",
        "Now design the measurement plan: exact metrics, sampling cadence, and thresholds that would tell an operator within one week whether this is working.",
        "Next, work through the failure cascade step by step: first failure, detection lag, blast radius, and the cheapest circuit-breaker at each step.",
        "Now re-examine costs you treated as fixed: which become variable at 10x scale, and how does that reorder your priorities?",
        "Next, take the perspective of the smallest participant with the least resources and rewrite the plan so it still works for them.",
        "Now identify every place your argument relies on trust, reputation, or goodwill, and replace one of them with a verifiable mechanism.",
        "Next, produce the decision tree an operator faces in the first 24 hours, with the information available at each branch and the cost of waiting.",
        "Now challenge your own numbers: recompute the key figure with pessimistic inputs and state how much margin remains.",
        "Next, explore the interaction with regulation and liability: which rule, if enforced strictly, changes the design most?",
        "Now synthesise everything so far into a ranked implementation sequence, justifying why each step must precede the next.",
        "Next, write the pre-mortem: it is one year later and this failed publicly; reconstruct the three most plausible causes from today's evidence.",
        "Now examine timing and sequencing risk: what must be true about the external environment, and what is the plan if it arrives late or early?",
        "Next, find the hidden coupling between two parts of your design that you treated as independent, and analyse the joint failure mode.",
        "Now produce the final operator checklist with pass/fail criteria for each item, then audit your own checklist for gaps.",
        "Finally, state the strongest remaining objection to your whole position in its most persuasive form, answer it, and name what would change your mind.",
    ];
    for turn in 1..turns {
        let mut p = render_followup(followup_idx(initial_idx, turn, agent_num, attempt_seq), initial_idx);
        if turn > 12 {
            p.push_str("\n\n");
            p.push_str(LONG_ANGLES[(turn - 13) % LONG_ANGLES.len()]);
            p.push_str(&format!("\n\nThis is research turn {} of the continuing investigation: explicitly build on, correct, or extend your previous answers — do not restart, do not repeat earlier material verbatim, and end with the next open question your analysis raises.", turn + 1));
        }
        out.push(p);
    }
    out
}

/// Total estimated input tokens over all turns of a session
/// (escrow sizing must not size a multi-turn session as 1 turn).
pub fn session_prompt_tokens(initial_idx: usize, turns: usize, agent_num: usize, attempt_seq: usize) -> f64 {
    session_prompts(initial_idx, turns, agent_num, attempt_seq)
        .iter()
        .map(|p| prompt_tokens_estimate(p))
        .sum()
}


/// Full-context dossier prompts (#99): each turn is a standalone
/// ~38k-token research dossier (context reset in bridge), built
/// from distinct topic x analytical-lens briefs — every section
/// is a different real research task, rotation varies by agent,
/// attempt and turn, never a repeated paragraph. The closing
/// task asks for cross-section synthesis in ~250 words (output
/// cap 256 in bridge), so the compute is reading/reasoning over
/// the dossier, exactly the evidenced shape. Target ~150k
/// chars (~37.5k tokens at chars/4) leaving output margin
/// inside the 14B 40,960 context limit.
pub fn full_context_prompts(initial_idx: usize, turns: usize, agent_num: usize, attempt_seq: usize) -> Vec<String> {
    let turns = turns.clamp(1, 16); // #103 big rungs to 16 turns
    (0..turns)
        .map(|turn| {
            let mut out = String::with_capacity(163_000);
            out.push_str(&format!(
                "You are given a research dossier of {} independent briefs (turn {} of a multi-part review). Read the whole dossier, then answer the synthesis task at the end in about 250 words. Do not summarise brief by brief.\n\n",
                180, turn + 1
            ));
            // Stride 37 is coprime with 48*24=1152 section combos.
            let start = (initial_idx * 131 + agent_num * 977 + attempt_seq * 389 + turn * 541) % 1152;
            for i in 0..180usize {
                let combo = (start + i * 37) % 1152;
                let topic = PROMPT_TOPICS[combo % 48];
                let lens = FOLLOWUP_POOL[(combo / 48) % 24].replace("{topic}", topic);
                out.push_str(&format!("## Brief {}: {}\n{}\n\n", i + 1, topic, lens));
                if out.len() >= 158_000 { // #103 fuller dossier ~39.8k tokens (was 37.8k), margin under 40960-256
                    break;
                }
            }
            out.push_str(
                "Synthesis task: across the whole dossier, identify (1) the three mechanisms that recur in the most unrelated briefs and why they recur, (2) one place where two briefs make incompatible assumptions, naming both brief numbers, and (3) the single measurement that would most reduce uncertainty across the dossier. Answer in about 250 words, citing brief numbers.",
            );
            out
        })
        .collect()
}

#[cfg(test)]
mod prompt_pool_tests {
    use super::*;

    fn word_count(s: &str) -> usize {
        s.split_whitespace().count()
    }

    #[test]
    fn pool_shape_and_uniqueness() {
        assert_eq!(PROMPT_POOL.len(), 48);
        assert_eq!(FOLLOWUP_POOL.len(), 24);
        let mut init: Vec<&str> = PROMPT_POOL.to_vec();
        init.sort_unstable();
        init.dedup();
        assert_eq!(init.len(), 48, "duplicate initial prompt");
        let mut fol: Vec<&str> = FOLLOWUP_POOL.to_vec();
        fol.sort_unstable();
        fol.dedup();
        assert_eq!(fol.len(), 24, "duplicate follow-up");
        for p in PROMPT_POOL {
            let w = word_count(p);
            assert!((140..=230).contains(&w), "initial input {w} words");
            assert!(!p.contains("{topic}"));
        }
        for f in FOLLOWUP_POOL {
            let w = word_count(f);
            assert!((130..=200).contains(&w), "follow-up input {w} words");
            assert_eq!(f.matches("{topic}").count(), 1);
        }
        for (i, kind) in FOLLOWUP_KINDS.iter().enumerate() {
            assert_eq!(*kind, ["critique", "expand", "examples", "edge", "synthesis", "applied"][i / 4]);
        }
    }

    #[test]
    fn selection_distinctness() {
        let agents = [1usize, 6, 7, 8, 10];
        for day in [0u64, 1, 37, 20_000] {
            // Fleet distinct at the same attempt count.
            for seq in 0..24 {
                let mut idxs: Vec<usize> =
                    agents.iter().map(|a| initial_prompt_idx(day, seq, *a)).collect();
                idxs.sort_unstable();
                idxs.dedup();
                assert_eq!(idxs.len(), agents.len());
            }
            // No repeat within an agent's 24 attempts; parallel
            // slots (seq, seq+1, seq+2) distinct.
            for a in agents {
                let mut idxs: Vec<usize> =
                    (0..24).map(|s| initial_prompt_idx(day, s, a)).collect();
                idxs.sort_unstable();
                idxs.dedup();
                assert_eq!(idxs.len(), 24);
            }
        }
        // Daily rotation: 48 distinct starting points.
        let mut starts: Vec<usize> = (0..48).map(|d| initial_prompt_idx(d, 0, 1)).collect();
        starts.sort_unstable();
        starts.dedup();
        assert_eq!(starts.len(), 48);
        // In-flight dedupe advances past collisions.
        assert_eq!(next_free_prompt_idx(3, &[3, 8]), 13);
        assert_eq!(next_free_prompt_idx(3, &[]), 3);
    }

    #[test]
    fn followup_rotation() {
        for init in 0..48 {
            let mut kinds: Vec<usize> =
                (1..=6).map(|t| followup_idx(init, t, 1, 0) / 4).collect();
            kinds.sort_unstable();
            kinds.dedup();
            assert_eq!(kinds.len(), 6, "six turns must cover six kinds");
            let mut tmpls: Vec<usize> =
                (1..=12).map(|t| followup_idx(init, t, 1, 0)).collect();
            tmpls.sort_unstable();
            tmpls.dedup();
            assert_eq!(tmpls.len(), 12, "no template repeat within 12 turns");
        }
        // Rendered follow-up names the topic, leaves no placeholder.
        let r = render_followup(followup_idx(0, 1, 1, 0), 0);
        assert!(r.contains(PROMPT_TOPICS[0]));
        assert!(!r.contains("{topic}"));
    }

    #[test]
    fn full_context_dossier_shape() {
        let ps = full_context_prompts(3, 4, 1, 0);
        assert_eq!(ps.len(), 4);
        for p in &ps {
            let toks = p.len() / 4;
            assert!((36_000..=40_000).contains(&toks), "dossier ~39.5k tokens, got {toks}");
            assert!(p.contains("Synthesis task"));
        }
        // Turns and agents differ (varied corpus, no repeats).
        let mut uniq = ps.clone(); uniq.sort(); uniq.dedup();
        assert_eq!(uniq.len(), 4);
        assert_ne!(full_context_prompts(3, 1, 6, 0)[0], ps[0]);
        // No section repeats within one dossier.
        let heads: Vec<&str> = ps[0].lines().filter(|l| l.starts_with("## Brief")).collect();
        let mut h = heads.clone(); h.sort(); h.dedup();
        assert_eq!(h.len(), heads.len(), "brief headings unique");
    }
    #[test]
    fn session_prompts_and_excerpt() {
        let one = session_prompts(3, 1, 1, 0);
        assert_eq!(one.len(), 1);
        let three = session_prompts(3, 3, 1, 0);
        assert_eq!(three.len(), 3);
        assert!(three[1].contains(PROMPT_TOPICS[3]) && three[2].contains(PROMPT_TOPICS[3]));
        assert!(session_prompt_tokens(3, 3, 1, 0) > session_prompt_tokens(3, 1, 1, 0) * 2.0);
        // Regime-B long: 30 unique follow-ups (24 templates cycle
        // with turn-numbered research angles, never verbatim repeats).
        let long = session_prompts(3, 30, 1, 0);
        assert_eq!(long.len(), 30);
        let mut uniq = long.clone(); uniq.sort(); uniq.dedup();
        assert_eq!(uniq.len(), 30, "long follow-ups must be unique");
        let long = (0..500).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let r = render_followup_with_excerpt(0, 0, &long);
        assert!(r.contains("w0") && r.contains("w499") && !r.contains("w300"));
        assert_eq!(render_followup_with_excerpt(0, 0, ""), render_followup(0, 0));
    }
}
