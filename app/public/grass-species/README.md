# Grass species photos

Drop one JPG per species here, browser-accessible at `/grass-species/<slug>.jpg`. The wizard's grass-species gallery picks them up automatically; missing photos degrade to a description-only card.

## Convention

- 1200x800 (3:2 landscape), JPG, under 200 KB after optimization
- Filename matches the species slug used in `crates/localsky-model/src/config/schema.rs`:
  - `st_augustine.jpg`, `bermuda.jpg`, `zoysia.jpg`, `bahia.jpg`, `centipede.jpg`
  - `kentucky_bluegrass.jpg`, `tall_fescue.jpg`, `perennial_ryegrass.jpg`
  - `ornamental_shrubs.jpg`, `vegetable_garden.jpg`, `drip_xeriscape.jpg`, `other.jpg`

## License

Photos checked into this directory must be Apache-2.0 compatible (CC0, CC-BY, or original work). Include a `<slug>.LICENSE` text file with attribution when the source requires it.
