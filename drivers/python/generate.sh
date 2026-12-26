#!/bin/sh
# Generates denlab_drivers/driver_pb2.py from the schema of the driver protocol.
# Needs grpcio-tools (requirements-dev.txt).
set -e
cd "$(dirname "$0")"
python -m grpc_tools.protoc -I ../../proto/denlab/driver/v1 --python_out=denlab_drivers driver.proto
