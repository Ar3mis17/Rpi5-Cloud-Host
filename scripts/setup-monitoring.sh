#!/usr/bin/env bash
# Optional monitoring with Prometheus: metrics of the computer, of all containers and, from
# collect-metrics.sh, of the platform. Run it again to update an earlier installation:
#
#   scripts/setup-monitoring.sh
#
# Everything only listens on this computer. To look at Prometheus from another one, use
#   ssh -L 9090:127.0.0.1:9090 ar3mis@<address of the Raspberry Pi>
# and open http://localhost:9090 there.

set -euo pipefail
. "$(dirname "$0")/common.sh"

# download PROJECT NAME: unpacks a release from GitHub into the current directory
download() {
    local url="https://github.com/prometheus/$1/releases/download"
    wget -q "$url/$2" "$url/${2%/*}/sha256sums.txt"
    grep " ${2##*/}\$" sha256sums.txt | sha256sum --check --quiet
    tar -xzf "${2##*/}"
}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

echo "Setting up monitoring for Ar3mis Cloud..."

# Install Prometheus
if ! command -v prometheus &> /dev/null; then
    echo "Installing Prometheus..."
    PROM_VERSION="2.47.2"
    download prometheus "v${PROM_VERSION}/prometheus-${PROM_VERSION}.linux-arm64.tar.gz"
    sudo cp "prometheus-${PROM_VERSION}.linux-arm64/prometheus" /usr/local/bin/
    sudo cp "prometheus-${PROM_VERSION}.linux-arm64/promtool" /usr/local/bin/
fi
id prometheus &> /dev/null || sudo useradd --system --no-create-home --shell /bin/false prometheus
sudo install -d -o prometheus -g prometheus /etc/prometheus /var/lib/prometheus

# cAdvisor itself uses port 8080, where Pi-hole often has its admin page. A container that is
# there already keeps the port it has.
CADVISOR_PORT=$(docker port cadvisor 8080/tcp 2> /dev/null | sed -n '1s/.*://p') || true
CADVISOR_PORT=${CADVISOR_PORT:-8081}

# Create Prometheus config for Ar3mis Cloud
if [[ -e /etc/prometheus/prometheus.yml ]]; then
    sudo cp /etc/prometheus/prometheus.yml "/etc/prometheus/prometheus.yml.before-$(date +%Y%m%d%H%M%S)"
fi
sudo tee /etc/prometheus/prometheus.yml > /dev/null << EOF
global:
  scrape_interval: 15s
  evaluation_interval: 15s

scrape_configs:
  - job_name: 'prometheus'
    static_configs:
      - targets: ['localhost:9090']
        labels:
          service: 'prometheus'

  # Also has the metrics of Ar3mis Cloud, which start with ar3mis_.
  - job_name: 'node-exporter'
    static_configs:
      - targets: ['localhost:9100']
        labels:
          service: 'node-exporter'

  - job_name: 'cadvisor'
    static_configs:
      - targets: ['localhost:${CADVISOR_PORT}']
        labels:
          service: 'cadvisor'
EOF

# Create Prometheus systemd service
sudo tee /etc/systemd/system/prometheus.service > /dev/null << 'EOF'
[Unit]
Description=Prometheus
Wants=network-online.target
After=network-online.target

[Service]
User=prometheus
Group=prometheus
Type=simple
ExecStart=/usr/local/bin/prometheus \
    --config.file /etc/prometheus/prometheus.yml \
    --storage.tsdb.path /var/lib/prometheus/ \
    --web.console.libraries=/etc/prometheus/console_libraries \
    --web.console.templates=/etc/prometheus/consoles \
    --web.listen-address=127.0.0.1:9090
Restart=on-failure

[Install]
WantedBy=multi-user.target
EOF

# Install Node Exporter
if ! command -v node_exporter &> /dev/null; then
    echo "Installing Node Exporter..."
    NODE_VERSION="1.7.0"
    download node_exporter "v${NODE_VERSION}/node_exporter-${NODE_VERSION}.linux-arm64.tar.gz"
    sudo cp "node_exporter-${NODE_VERSION}.linux-arm64/node_exporter" /usr/local/bin/
fi
id node_exporter &> /dev/null || sudo useradd --system --no-create-home --shell /bin/false node_exporter
# collect-metrics.sh writes to this directory.
sudo install -d /var/lib/node_exporter

sudo tee /etc/systemd/system/node_exporter.service > /dev/null << 'EOF'
[Unit]
Description=Node Exporter
Wants=network-online.target
After=network-online.target

[Service]
User=node_exporter
Group=node_exporter
Type=simple
ExecStart=/usr/local/bin/node_exporter \
    --collector.systemd \
    --collector.textfile.directory=/var/lib/node_exporter \
    --web.listen-address=127.0.0.1:9100
Restart=on-failure

[Install]
WantedBy=multi-user.target
EOF

# Install cAdvisor for Docker metrics
if ! docker container inspect cadvisor &> /dev/null; then
    echo "Starting cAdvisor container..."
    docker run -d \
        --name=cadvisor \
        --restart=unless-stopped \
        --volume=/:/rootfs:ro \
        --volume=/var/run:/var/run:ro \
        --volume=/sys:/sys:ro \
        --volume=/var/lib/docker/:/var/lib/docker:ro \
        --volume=/dev/disk/:/dev/disk:ro \
        --publish="127.0.0.1:${CADVISOR_PORT}:8080" \
        gcr.io/cadvisor/cadvisor:v0.49.1
elif docker port cadvisor | grep -Eq '(0\.0\.0\.0|\[::\]):'; then
    echo "Warning: the cadvisor container of an earlier version can be reached from the whole network." >&2
    echo "It holds no data. Replace it with: docker rm -f cadvisor && scripts/setup-monitoring.sh" >&2
fi

# Enable and start services
sudo systemctl daemon-reload
sudo systemctl enable prometheus node_exporter
sudo systemctl restart prometheus node_exporter
sudo "$APP_DIR/scripts/install-services.sh"

echo ""
echo "Monitoring setup complete. On this computer:"
echo "Prometheus: http://localhost:9090"
echo "Node Exporter: http://localhost:9100/metrics"
echo "cAdvisor: http://localhost:${CADVISOR_PORT}"
